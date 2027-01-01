package com.weilliptic.weilwallet;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import com.google.adk.JsonBaseModel;
import com.google.adk.tools.AgentTool;
import com.google.genai.types.Content;
import com.google.genai.types.Part;

import com.weilliptic.weilwallet.adk.Applet;
import com.weilliptic.weilwallet.adk.Call;
import com.weilliptic.weilwallet.adk.Hook;
import com.weilliptic.weilwallet.adk.StreamAudit;
import com.weilliptic.weilwallet.adk.WeilAction;
import com.weilliptic.weilwallet.adk.WeilAgentServer;
import com.weilliptic.weilwallet.adk.WeilEvent;
import com.weilliptic.weilwallet.adk.WeilPlugin;
import com.weilliptic.weilwallet.adk.WeilRemoteAgent;
import com.weilliptic.weilwallet.adk.WeilResult;

import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;

/**
 * One trace per agent run on the {@code weilchain::weil} applet, as the
 * Python SDK's {@code weil_ai.tracer} keeps it: the user's prompt as the
 * root, then every tool call as a node with its arguments and result,
 * published as one entry on the organisation's {@code audits} topic when the
 * run ends.
 *
 * <p>The trace is a graph, not a list. Each node is the applet's
 * {@code TraceEvent}, {@code {id, parent_id, event_type, content}}, and
 * {@code parent_id} says what it follows: null for the prompt itself. As in
 * the Python SDK, each agent that runs gets a node and its steps follow it,
 * so agents running side by side, under a ParallelAgent, each keep their own
 * branch. Tools the model asks for in one response are siblings under the
 * same parent, whether ADK runs them one after another or in parallel; a
 * tool the model asks for later follows the agent's last tool.</p>
 *
 * <ol>
 *   <li><b>Run start</b> ({@link Hook#USER_MESSAGE}): a new trace id, and
 *       {@code add_trace(trace_id, root, [])} with the user's message as the
 *       root. The applet records the signing wallet as the trace's invoker.</li>
 *   <li><b>Each agent</b> ({@link Hook#BEFORE_AGENT}): a {@code subtrace} node,
 *       {@code {"agent", "root", "wallet"}}, after the transfer that handed
 *       over to it, else after its parent agent's latest node. When it ends
 *       ({@link Hook#AFTER_AGENT}), its parent's next step follows its last
 *       one.</li>
 *   <li><b>Each model response</b> ({@link Hook#AFTER_MODEL}): the tools it
 *       asks for will hang off the agent's latest node.</li>
 *   <li><b>Each tool</b> ({@link Hook#BEFORE_TOOL}, then {@link Hook#AFTER_TOOL}):
 *       a node id and parent before it runs, then {@code build_trace(trace_id,
 *       event)} after, with {@code event_type} {@code tool_call} and
 *       {@code content} {@code {"args", "result", "tool", "agent", "wallet"}}
 *       as Python's {@code json.dumps(..., sort_keys=True)} writes it. The
 *       arguments carry {@code "_weil": {"framework": "adk", "tool_call_id":
 *       ...}}. After the tool, so its result is in the trace; a refused tool's
 *       refusal is its result, and a failed tool ({@link Hook#TOOL_ERROR}) has
 *       {@code {"error": ...}} as its result.</li>
 *   <li><b>Run end</b> ({@link Hook#AFTER_RUN}, or {@link Hook#RUN_ERROR}):
 *       {@code embed_trace}, which returns the embedding of each chunk of the
 *       trace's text, and {@code index_trace} with what it returned, for
 *       similarity search; then the trace this run
 *       kept in memory as it sent its nodes published to
 *       {@code publisher::<org>} on topic {@code audits}, with no
 *       {@code get_trace} to read it back.</li>
 * </ol>
 *
 * <p>Sub-agents an agent transfers to run inside the same run, so they add
 * to its trace. A sub-agent behind an {@link AgentTool} that is handed the
 * plugin runs as a run of its own: before the tool runs, a link to the call
 * goes into the calling session's state under {@link #LINK_STATE_PREFIX},
 * which ADK copies into the sub-agent's session, and the sub-agent run that
 * finds it adds to the caller's trace, its agents under the tool call. A run
 * is matched by that link, never by what it was asked, so one user's run is
 * never taken for another's. An agent tool made without plugins runs its
 * agent untraced, and is reported once. Every step is best effort: a failure
 * is reported through the plugin's {@code onError} and never stops the
 * agent.</p>
 *
 * <p>Over A2A the trace follows the call. {@link
 * com.weilliptic.weilwallet.adk.Weil#remoteTool} sends this run's trace id and
 * the tool call's node in the signed message, as {@code weil_trace}, and so
 * does {@link com.weilliptic.weilwallet.adk.Weil#remoteAgent} when the
 * conversation is handed over: its hand-over is a {@code remote_agent} node,
 * {@code {"remote_agent", "result", "agent", "wallet"}}, after the transfer, with the remote agent's
 * reply as its result. The
 * agent {@link WeilAgentServer} serves adds its run to that trace instead of
 * starting one: a {@code subtrace} node, {@code {"root": request, "agent",
 * "wallet"}}, under the caller's node, signed by the served agent. Only the run
 * that started the trace indexes and publishes it, so one prompt is one trace
 * however many agents it reaches.</p>
 *
 * <p>The actions are non-blocking and only build the calls; the plugin's
 * {@link com.weilliptic.weilwallet.adk.Dispatcher} sends them. On the
 * ordered background queue {@link com.weilliptic.weilwallet.adk.Weil#plugin}
 * gives it, they go out one at a time in the order made, so a trace is
 * started before its nodes, and the agent waits for none of them. They are
 * sent fire-and-forget: a call Sentinel refuses is reported, one the chain
 * rejects later is not. Each node is also kept in memory as it is made, and
 * that copy is what the run publishes at its end, so publishing reads nothing
 * back from the chain. A served run that joined a caller's trace hands its
 * copy back with its reply, and the caller adds it to its own, so the
 * published copy holds every agent's nodes; each node names the agent and
 * wallet that made it.</p>
 */
public final class TraceAction {

    /** The applet traces are kept on: {@code weilchain::weil}. */
    public static final Applet TRACER = Applet.systemic("weilchain");

    /** The topic a finished trace is published on, as in the Python SDK. */
    public static final String TOPIC = "audits";

    private static final ObjectMapper JSON = new ObjectMapper();

    /** Embedding and indexing a finished trace, while its last writes settle. */
    private static final int INDEX_ATTEMPTS = 5;
    private static final long REINDEX_FIRST_DELAY_MS = 200;

    /** One run: its own trace, or a part of another run's when an {@link AgentTool} started it. */
    private static final class Run {
        /** The run whose trace this is: this run, unless an {@link AgentTool} started it. */
        final Run owner;
        final String traceId;
        final String root;
        volatile boolean started;

        /**
         * What the run's first agent hangs under: null (the prompt) for a run
         * with a trace of its own, the {@link AgentTool} call's node for a
         * sub-agent run, the caller's node for a served run that joined it.
         */
        final String base;
        /** Set once the run has ended, so an {@link AgentTool} call it left open is never claimed. */
        volatile boolean ended;

        // Guarded by owner.
        /** The events sent, kept in memory so the run's end need not call get_trace. */
        final List<Map<String, Object>> trace = new ArrayList<>();
        /**
         * The latest node of each agent running in this run, by agent name:
         * what its next step follows. Per agent, so agents running at the same
         * time, under a ParallelAgent, each keep their own branch.
         */
        final Map<String, String> last = new HashMap<>();
        /** The parent of the tools each agent's latest model response asked for, by agent name. */
        final Map<String, String> turn = new HashMap<>();
        /** The run's latest node, whoever made it: the parent of last resort for a remote call. */
        String latest;
        /** The {@code transfer_to_agent} node whose target agent has not started yet. */
        String transfer;
        final Map<String, Node> calls = new HashMap<>();
        /** Tool calls already recorded as failed, so an error callback's recovery adds no second node. */
        final Set<String> failed = new HashSet<>();
        /** The {@link AgentTool} calls this run made that a sub-agent run may still claim. */
        final Set<String> links = new HashSet<>();
        /** Set by the first of after_run and run_error to index the trace. */
        boolean indexed;
        /**
         * True for a served run that adds to its A2A caller's trace: the caller
         * started it, and indexes and publishes it, so this run does neither.
         */
        final boolean joined;
        /** For a joined run, the caller's node it hangs under. */
        final String joinedParent;

        /** A run with a trace of its own. */
        Run(String root) {
            this.owner = this;
            this.traceId = UUID.randomUUID().toString();
            this.root = root;
            this.base = null;
            this.joined = false;
            this.joinedParent = null;
        }

        /** A sub-agent run that adds to {@code owner}'s trace, under the tool call node {@code base}. */
        Run(Run owner, String root, String base) {
            this.owner = owner;
            this.traceId = owner.traceId;
            this.root = root;
            this.base = base;
            this.joined = owner.joined;
            this.joinedParent = null;
        }

        /**
         * A served run that adds to the remote caller's trace {@code traceId},
         * under the caller's node {@code joinedParent}.
         */
        Run(String traceId, String root, String joinedParent) {
            this.owner = this;
            this.traceId = traceId;
            this.root = root;
            this.base = joinedParent;
            this.joined = true;
            this.joinedParent = joinedParent;
        }

        boolean ownsTrace() {
            return owner == this;
        }

        /** Where a step of {@code agent} goes: after its latest node, or under the run's base. */
        String parentFor(String agent) {
            String parent = agent == null ? null : last.get(agent);
            return parent != null ? parent : base;
        }
    }

    /**
     * A tool call's node, decided before the tool runs; {@code link} names the
     * {@link AgentTool} call a sub-agent run claims, null for other tools.
     */
    private record Node(String id, String parentId, String link) {}

    /** An {@link AgentTool} call whose sub-agent run has not started yet. */
    private record Pending(String root, Run run, String parentId) {}

    /**
     * Key prefix, in the calling session's state, of an {@link AgentTool}
     * call's link. ADK copies that state into the sub-agent's new session, so
     * the sub-agent run finds the exact call that started it, and only runs
     * started from that session can. {@code temp:} keys are never saved.
     */
    static final String LINK_STATE_PREFIX = "temp:weil_trace_link:";

    /** Agent tools already warned about, by name: they run their agent without the Weil plugin. */
    private static final Set<String> WARNED = ConcurrentHashMap.newKeySet();

    /** Every TraceAction made, so a remote call can find the trace of the run it is part of. */
    private static final Set<TraceAction> LIVE = ConcurrentHashMap.newKeySet();

    private final Map<String, Run> runs = new ConcurrentHashMap<>();
    /**
     * The trace of each of the last runs to end, by run, so the records made
     * as a run ends, after its trace is let go, still name it.
     */
    private final Map<String, String> ended = java.util.Collections.synchronizedMap(
        new java.util.LinkedHashMap<String, String>() {
            @Override
            protected boolean removeEldestEntry(Map.Entry<String, String> eldest) {
                return size() > 1000;
            }
        });
    /** {@link AgentTool} calls in flight that a sub-agent run may claim, by link. */
    private final Map<String, Pending> pending = new ConcurrentHashMap<>();

    /**
     * The nodes of each of the last joined runs to end, by trace and the
     * caller's node, until the server hands them back with the reply.
     */
    private static final Map<String, List<Map<String, Object>>> JOINED_STEPS =
        java.util.Collections.synchronizedMap(
            new java.util.LinkedHashMap<String, List<Map<String, Object>>>() {
                @Override
                protected boolean removeEldestEntry(Map.Entry<String, List<Map<String, Object>>> eldest) {
                    return size() > 1000;
                }
            });

    private TraceAction() {}

    /** The actions that trace every run, for {@link WeilPlugin.Builder#withActions}. */
    public static WeilAction[] actions() {
        TraceAction trace = new TraceAction();
        LIVE.add(trace);
        return trace.build();
    }

    /**
     * The id of the trace run {@code invocationId} is part of, for audit
     * records to name; null when the run is not traced or its trace has not
     * started. A sub-agent's run, and a served run that joined its caller's
     * trace, name that trace.
     */
    public static String traceId(String invocationId) {
        if (invocationId == null) {
            return null;
        }
        for (TraceAction trace : LIVE) {
            Run run = trace.runs.get(invocationId);
            if (run != null && run.owner.started) {
                return run.traceId;
            }
            String ended = trace.ended.get(invocationId);
            if (ended != null) {
                return ended;
            }
        }
        return null;
    }

    /**
     * What a hand-over to remote agent {@code agentName} in run
     * {@code invocationId} carries so that agent joins this trace: the trace
     * id, and the hand-over's own node as parent. Null when the run is not
     * traced.
     */
    public static Map<String, Object> remoteAgentContext(String invocationId, String agentName) {
        if (invocationId == null) {
            return null;
        }
        for (TraceAction trace : LIVE) {
            Run run = trace.runs.get(invocationId);
            if (run == null || !run.owner.started) {
                continue;
            }
            String parent;
            synchronized (run.owner) {
                Node node = run.calls.get(agentKey(agentName));
                parent = node != null ? node.id() : run.latest;
            }
            Map<String, Object> context = new HashMap<>();
            context.put("trace_id", run.traceId);
            context.put("parent_id", parent);
            return context;
        }
        return null;
    }

    private static String agentKey(String agentName) {
        return "agent:" + agentName;
    }

    /**
     * What a remote call made by tool call {@code functionCallId} of run
     * {@code invocationId} carries so the remote agent joins this trace:
     * {@code {"trace_id", "parent_id"}}, the parent being that tool call's
     * node. Null when the run is not traced, or its trace was never started.
     */
    public static Map<String, Object> remoteContext(String invocationId, String functionCallId) {
        if (invocationId == null) {
            return null;
        }
        for (TraceAction trace : LIVE) {
            Run run = trace.runs.get(invocationId);
            if (run == null || !run.owner.started) {
                continue;
            }
            String parent;
            synchronized (run.owner) {
                Node node = functionCallId == null ? null : run.calls.get("call:" + functionCallId);
                parent = node != null ? node.id() : run.latest != null ? run.latest : run.base;
            }
            Map<String, Object> context = new HashMap<>();
            context.put("trace_id", run.traceId);
            context.put("parent_id", parent);
            return context;
        }
        return null;
    }

    private WeilAction[] build() {
        // Each build step keeps the trace's bookkeeping and returns the call
        // to send, or null when there is none; the plugin's dispatcher sends
        // it. Non-blocking: a trace that cannot be written is reported, and
        // the agent carries on. Indexing comes before publishing, as the two
        // run-end actions are registered.
        return new WeilAction[] {
            WeilAction.named("trace:start").on(Hook.USER_MESSAGE).nonBlocking()
                .build(this::start)
                .done(),
            WeilAction.named("trace:turn").on(Hook.AFTER_MODEL).nonBlocking()
                .build(this::turn)
                .done(),
            WeilAction.named("trace:tool-start").on(Hook.BEFORE_TOOL).nonBlocking()
                .build(this::beforeTool)
                .done(),
            WeilAction.named("trace:tool").on(Hook.AFTER_TOOL, Hook.TOOL_ERROR).nonBlocking()
                .build(this::afterTool)
                .done(),
            WeilAction.named("trace:agent-start").on(Hook.BEFORE_AGENT).nonBlocking()
                .build(this::beforeAgent)
                .done(),
            WeilAction.named("trace:agent-end").on(Hook.AFTER_AGENT).nonBlocking()
                .build(this::afterAgent)
                .done(),
            WeilAction.named("trace:index").on(Hook.AFTER_RUN, Hook.RUN_ERROR).nonBlocking()
                .build(this::embed)
                .onResult(this::index)
                .done(),
            WeilAction.named("trace:end").on(Hook.AFTER_RUN, Hook.RUN_ERROR).nonBlocking()
                .build(this::publish)
                .done(),
        };
    }

    private Call start(WeilEvent ev) {
        String runId = ev.invocationId();
        if (runId == null || ev.identity() == null || runs.containsKey(runId)) {
            return null; // already traced: this run's own trace takes the events
        }
        String root = root(ev);
        Pending parent = claim(invocationContext(ev), root);
        if (parent != null) {
            // A sub-agent run behind an AgentTool: it adds to its caller's
            // trace, its first agent under the tool call that started it.
            runs.putIfAbsent(runId, new Run(parent.run().owner, root, parent.parentId()));
            return null;
        }
        Map<String, Object> remote = WeilAgentServer.callerTrace(invocationContext(ev));
        if (remote != null) {
            // A served run whose A2A caller sent its trace: it adds to that
            // trace, under the caller's node. No add_trace: the trace exists,
            // and add_trace would replace it.
            Run run = new Run((String) remote.get("trace_id"), root, (String) remote.get("parent_id"));
            if (runs.putIfAbsent(runId, run) == null) {
                run.started = true;
            }
            return null;
        }
        Run run = new Run(root);
        if (runs.putIfAbsent(runId, run) != null) {
            return null;
        }
        Map<String, Object> args = new LinkedHashMap<>();
        args.put("trace_id", run.traceId);
        args.put("root", root);
        args.put("trace", List.of());
        run.started = true;
        return call("add_trace", args);
    }

    private static com.google.adk.agents.InvocationContext invocationContext(WeilEvent ev) {
        if (ev.invocationContext() != null) {
            return ev.invocationContext();
        }
        return ev.callbackContext() != null ? ev.callbackContext().invocationContext() : null;
    }

    /**
     * An agent starts: a {@code subtrace} node, {@code {"agent", "root",
     * "wallet"}}, as the Python SDK records one, that the agent's steps
     * follow. It hangs under the transfer that handed over to it, else after
     * its parent agent's latest node, else under the run's base. A hand-over
     * to a remote agent gets its {@code remote_agent} node instead, decided
     * now so the call can name it as the parent the remote run hangs under.
     */
    private Call beforeAgent(WeilEvent ev) {
        Run run = run(ev);
        if (run == null || !run.owner.started || ev.agent() == null) {
            return null;
        }
        String name = ev.agent().name();
        String nodeId = UUID.randomUUID().toString();
        synchronized (run.owner) {
            String parentId;
            if (run.transfer != null) {
                parentId = run.transfer;
                run.transfer = null;
            } else {
                parentId = run.parentFor(parentName(ev.agent()));
            }
            if (ev.agent() instanceof WeilRemoteAgent) {
                run.calls.put(agentKey(name), new Node(nodeId, parentId, null));
                return null;
            }
            run.last.put(name, nodeId);
            run.turn.remove(name);
            run.latest = nodeId;
            Map<String, Object> content = new LinkedHashMap<>();
            content.put("root", run.root);
            putWho(content, ev);
            return addNode(run.owner, node(nodeId, parentId, "subtrace", content));
        }
    }

    /**
     * An agent ends: its parent agent's next step follows the agent's latest
     * node. A hand-over to a remote agent ends with its node, the remote
     * agent's reply as the result.
     */
    private Call afterAgent(WeilEvent ev) {
        Run run = run(ev);
        if (run == null || !run.owner.started || ev.agent() == null) {
            return null;
        }
        String name = ev.agent().name();
        String parent = parentName(ev.agent());
        if (ev.agent() instanceof WeilRemoteAgent) {
            Node node;
            synchronized (run.owner) {
                node = run.calls.remove(agentKey(name));
                if (node == null) {
                    return null;
                }
                if (parent != null && run.last.containsKey(parent)) {
                    run.last.put(parent, node.id());
                }
                run.latest = node.id();
            }
            Map<String, Object> content = new LinkedHashMap<>();
            content.put("remote_agent", name);
            content.put("result", reply(invocationContext(ev), name));
            // Taken by the agent that handed over, which this event is not about.
            if (parent != null) {
                content.put("agent", parent);
            }
            if (ev.identity() != null) {
                content.put("wallet", ev.identity().address());
            }
            return addNode(run.owner, node(node.id(), node.parentId(), "remote_agent", content));
        }
        synchronized (run.owner) {
            String latest = run.last.remove(name);
            run.turn.remove(name);
            if (latest != null && parent != null && run.last.containsKey(parent)) {
                run.last.put(parent, latest);
            }
        }
        return null;
    }

    private static String parentName(com.google.adk.agents.BaseAgent agent) {
        com.google.adk.agents.BaseAgent parent = agent.parentAgent();
        return parent == null ? null : parent.name();
    }

    /** A model response: the tools it asks for are siblings, after this agent's latest node. */
    private Call turn(WeilEvent ev) {
        Run run = run(ev);
        if (run == null || ev.agentName() == null) {
            return null;
        }
        synchronized (run.owner) {
            run.turn.put(ev.agentName(), run.parentFor(ev.agentName()));
        }
        return null;
    }

    private Call beforeTool(WeilEvent ev) {
        Run run = run(ev);
        if (run == null || !run.owner.started) {
            return null;
        }
        String id = UUID.randomUUID().toString();
        String link = null;
        if (ev.tool() instanceof AgentTool agentTool) {
            if (includesPlugins(agentTool)) {
                link = linkSubAgent(ev, run, id);
            } else {
                warnUntraced(agentTool);
            }
        }
        synchronized (run.owner) {
            String agent = ev.agentName();
            String parentId = agent != null && run.turn.containsKey(agent)
                ? run.turn.get(agent)
                : run.parentFor(agent);
            run.calls.put(callKey(ev), new Node(id, parentId, link));
        }
        return null;
    }

    /**
     * Leave a link to this {@link AgentTool} call in the calling session's
     * state, which ADK copies into the sub-agent's new session: the sub-agent
     * run claims this exact call, not one that merely asked the same thing.
     * Written to the session's map itself, not through the tool's state, so
     * it is no state change of the call's event and is never saved. Null
     * when the state cannot be written; the sub-agent then keeps a trace of
     * its own.
     */
    private String linkSubAgent(WeilEvent ev, Run run, String nodeId) {
        Map<String, Object> state = sessionState(ev);
        if (state == null) {
            return null;
        }
        String link = UUID.randomUUID().toString();
        try {
            state.put(LINK_STATE_PREFIX + link, link);
        } catch (RuntimeException e) {
            return null;
        }
        pending.put(link, new Pending(childRoot(ev.toolArgs()), run, nodeId));
        synchronized (run.owner) {
            run.links.add(link);
        }
        return link;
    }

    /** The call is over: its sub-agent can no longer claim it, and the link leaves the state. */
    private void unlink(WeilEvent ev, Run run, String link) {
        if (link == null) {
            return;
        }
        pending.remove(link);
        synchronized (run.owner) {
            run.links.remove(link);
        }
        Map<String, Object> state = sessionState(ev);
        if (state != null) {
            try {
                state.remove(LINK_STATE_PREFIX + link);
            } catch (RuntimeException e) {
                // left in the state, where nothing claims it any more
            }
        }
    }

    /** The calling session's own state map, which ADK copies into an agent tool's new session. */
    private static Map<String, Object> sessionState(WeilEvent ev) {
        com.google.adk.agents.InvocationContext ctx = invocationContext(ev);
        return ctx == null || ctx.session() == null ? null : ctx.session().state();
    }

    /**
     * Whether ADK hands this agent tool's agent the caller's plugins. ADK
     * keeps the flag private; if it cannot be read, the tool counts as having
     * them, so its sub-agent can still join the trace.
     */
    private static boolean includesPlugins(AgentTool tool) {
        try {
            Field field = AgentTool.class.getDeclaredField("includePlugins");
            field.setAccessible(true);
            return field.getBoolean(tool);
        } catch (ReflectiveOperationException | RuntimeException e) {
            return true;
        }
    }

    /** Say once, per tool, that an agent tool runs its agent with no trace or audit. */
    private static void warnUntraced(AgentTool tool) {
        if (WARNED.add(tool.name())) {
            System.err.println("[weil] agent tool \"" + tool.name() + "\" runs its agent without the"
                + " Weil plugin, so that agent's steps are not traced or audited. Make it with"
                + " Weil.agentTool(agent), or AgentTool.create(agent, false, true).");
        }
    }

    /**
     * A tool ends: its {@code tool_call} node, {@code {"tool", "args",
     * "result", "agent", "wallet"}}. A failed tool is recorded too, with
     * {@code {"error": ...}} as its result, as the Python SDK records it; if
     * an error callback then recovers it, that adds no second node.
     */
    private Call afterTool(WeilEvent ev) {
        Run run = run(ev);
        if (run == null || !run.owner.started) {
            return null;
        }
        String key = callKey(ev);
        boolean failedNow = ev.hook() == Hook.TOOL_ERROR;
        Node node;
        synchronized (run.owner) {
            boolean failedBefore = run.failed.remove(key);
            node = run.calls.remove(key);
            if (failedBefore) {
                return null; // recorded when it failed
            }
            if (node == null) {
                // A tool refused before this trace saw it start.
                String agent = ev.agentName();
                node = new Node(UUID.randomUUID().toString(),
                    agent != null && run.turn.containsKey(agent) ? run.turn.get(agent) : run.parentFor(agent),
                    null);
            }
            if (failedNow) {
                // Kept until the run ends, for an after-tool that may follow a recovery.
                run.failed.add(key);
            }
            if (ev.agentName() != null) {
                run.last.put(ev.agentName(), node.id());
            }
            run.latest = node.id();
            if (!failedNow && ev.callbackContext() instanceof com.google.adk.tools.ToolContext tool
                && tool.actions().transferToAgent().isPresent()) {
                // The agent it hands over to starts under this call.
                run.transfer = node.id();
            }
        }
        unlink(ev, run, node.link());
        Map<String, Object> content = new LinkedHashMap<>();
        content.put("tool", ev.toolName());
        content.put("args", jsonable(withMetadata(ev.toolArgs(), ev.toolCallId())));
        content.put("result", failedNow ? failure(ev.error()) : jsonable(ev.toolResult()));
        putWho(content, ev);
        return addNode(run.owner, node(node.id(), node.parentId(), "tool_call", content));
    }

    private static Map<String, Object> failure(Throwable error) {
        Map<String, Object> result = new LinkedHashMap<>();
        result.put("error", error == null ? "failed"
            : error.getClass().getSimpleName() + ": " + error.getMessage());
        return result;
    }

    /** The text of the last event {@code agentName} wrote in this session, or null. */
    private static String reply(com.google.adk.agents.InvocationContext ctx, String agentName) {
        if (ctx == null || ctx.session() == null) {
            return null;
        }
        List<com.google.adk.events.Event> events = ctx.session().events();
        for (int i = events.size() - 1; i >= 0; i--) {
            com.google.adk.events.Event event = events.get(i);
            if (!agentName.equals(event.author())) {
                continue;
            }
            List<String> texts = new ArrayList<>();
            event.content().flatMap(Content::parts).orElse(List.of())
                .forEach(part -> part.text().filter(t -> !t.isBlank()).ifPresent(texts::add));
            if (!texts.isEmpty()) {
                return String.join("\n", texts);
            }
        }
        return null;
    }

    /**
     * {@code embed_trace} for a run's own trace, once, at its end. The platform
     * refuses to embed text inside a mutation, so this query returns the
     * vectors, waited for, and {@link #index} stores them.
     */
    private Call embed(WeilEvent ev) {
        Run run = run(ev);
        if (run == null || !run.ownsTrace() || !run.started || run.joined) {
            return null; // a sub-agent's or a joined run is indexed with its caller's
        }
        synchronized (run) {
            if (run.indexed) {
                return null;
            }
            run.indexed = true;
        }
        return Call.to(TRACER, "embed_trace").args(Map.of("trace_id", run.traceId)).hideArgs(false).build();
    }

    /**
     * {@code index_trace} with the vectors {@code embed_trace} returned, passed
     * on unchanged. The query can be answered from state slightly behind the
     * trace's last writes; {@code index_trace} refuses vectors that miss them,
     * so this waits for its answer and embeds the trace again.
     */
    private void index(WeilEvent ev, WeilResult embedded) throws Exception {
        long delay = REINDEX_FIRST_DELAY_MS;
        for (int attempt = 1; ; attempt++) {
            JsonNode vectors = embedded.decode();
            if (vectors != null && vectors.isTextual()) {
                vectors = JSON.readTree(vectors.asText()); // the applet's return value, as a JSON string
            }
            if (vectors == null || !vectors.isArray() || vectors.isEmpty()) {
                return;
            }
            Map<String, Object> args = new LinkedHashMap<>();
            args.put("trace_id", JSON.readTree(embedded.call().argsJson()).get("trace_id"));
            args.put("vectors", vectors);
            try {
                ev.identity().invoke(Call.to(TRACER, "index_trace").args(args).hideArgs(false).build()).decode();
                return;
            } catch (WeilResult.AppletException e) {
                if (attempt == INDEX_ATTEMPTS || !e.getMessage().contains("changed since it was embedded")) {
                    throw e;
                }
            }
            Thread.sleep(delay);
            delay *= 2;
            embedded = ev.identity().invoke(embedded.call());
        }
    }

    /**
     * A run's own trace, at its end: the copy kept in memory, published on
     * {@link #TOPIC} after the {@code index_trace} the index action sent.
     */
    private Call publish(WeilEvent ev) {
        Run run = ev.invocationId() == null ? null : runs.remove(ev.invocationId());
        if (run != null) {
            run.ended = true;
            // Agent tool calls the run never saw finish: no later run may claim them.
            synchronized (run.owner) {
                run.links.forEach(pending::remove);
                run.links.clear();
            }
        }
        if (run != null && run.owner.started) {
            ended.put(ev.invocationId(), run.traceId);
        }
        if (run != null && run.ownsTrace() && run.started && run.joined) {
            synchronized (run) {
                JOINED_STEPS.put(stepsKey(run.traceId, run.joinedParent), List.copyOf(run.trace));
            }
        }
        if (run == null || !run.ownsTrace() || !run.started || run.joined || ev.identity() == null) {
            return null; // a sub-agent's or a joined run is published with its caller's
        }
        Map<String, Object> publish = new LinkedHashMap<>();
        publish.put("topic", TOPIC);
        publish.put("payload", WeilAuth.pythonJson(localTrace(run)));
        return Call.to(Applet.byName(StreamAudit.publisherFor(ev.identity())), "publish")
            .args(publish)
            .hideArgs(false)
            .fireAndForget(true)
            .build();
    }

    /**
     * The nodes a served run that joined trace {@code traceId} under the
     * caller's node {@code parentId} made, taken once its run has ended, for
     * the reply to carry back; empty when there are none.
     */
    public static List<Map<String, Object>> takeJoinedSteps(String traceId, String parentId) {
        if (traceId == null) {
            return List.of();
        }
        List<Map<String, Object>> steps = JOINED_STEPS.remove(stepsKey(traceId, parentId));
        return steps == null ? List.of() : steps;
    }

    /**
     * Add {@code steps}, the nodes a remote agent added to this trace and
     * sent back with its reply, to the in-memory copy of run
     * {@code invocationId}. They are on the applet already, so nothing is sent.
     *
     * @return how many were added
     */
    public static int addRemoteSteps(String invocationId, List<?> steps) {
        if (invocationId == null || steps == null || steps.isEmpty()) {
            return 0;
        }
        for (TraceAction trace : LIVE) {
            Run run = trace.runs.get(invocationId);
            if (run == null || !run.owner.started) {
                continue;
            }
            int added = 0;
            synchronized (run.owner) {
                for (Object step : steps) {
                    Map<String, Object> node = validNode(step);
                    if (node != null) {
                        run.owner.trace.add(node);
                        added++;
                    }
                }
            }
            return added;
        }
        return 0;
    }

    private static Map<String, Object> validNode(Object step) {
        if (!(step instanceof Map<?, ?> map)
            || !(map.get("id") instanceof String id) || id.isBlank()
            || !(map.get("event_type") instanceof String type) || type.isBlank()
            || !(map.get("content") instanceof String content)) {
            return null;
        }
        Object parent = map.get("parent_id");
        if (parent != null && !(parent instanceof String)) {
            return null;
        }
        Map<String, Object> node = new LinkedHashMap<>();
        node.put("id", id);
        node.put("parent_id", parent);
        node.put("event_type", type);
        node.put("content", content);
        return node;
    }

    private static String stepsKey(String traceId, String parentId) {
        return traceId + "\n" + (parentId == null ? "" : parentId);
    }

    /** {@code event}'s {@code build_trace}, the event also kept in its trace's copy in memory. */
    private static Call addNode(Run owner, Map<String, Object> event) {
        Map<String, Object> args = new LinkedHashMap<>();
        args.put("trace_id", owner.traceId);
        args.put("event", event);
        synchronized (owner) {
            owner.trace.add(event);
        }
        return call("build_trace", args);
    }

    /**
     * Who made a node: the agent's name and the wallet it acts as, so a step
     * says which agent took it even where agents share a wallet. The applet
     * does not record who wrote a node.
     */
    private static void putWho(Map<String, Object> content, WeilEvent ev) {
        if (ev.agentName() != null) {
            content.put("agent", ev.agentName());
        }
        if (ev.identity() != null) {
            content.put("wallet", ev.identity().address());
        }
    }

    /** The trace as published: {@code {"trace_id", "root", "trace"}}, its events in the order made. */
    private static Map<String, Object> localTrace(Run run) {
        Map<String, Object> trace = new LinkedHashMap<>();
        trace.put("trace_id", run.traceId);
        trace.put("root", run.root);
        synchronized (run) {
            trace.put("trace", List.copyOf(run.trace));
        }
        return trace;
    }

    /** The applet's {@code TraceEvent} record. */
    private static Map<String, Object> node(String id, String parentId, String type, Map<String, Object> content) {
        Map<String, Object> event = new LinkedHashMap<>();
        event.put("id", id);
        event.put("parent_id", parentId);
        event.put("event_type", type);
        event.put("content", WeilAuth.sortedPythonJson(content));
        return event;
    }

    private Run run(WeilEvent ev) {
        return ev.invocationId() == null ? null : runs.get(ev.invocationId());
    }

    /**
     * The {@link AgentTool} call that started the run with session state
     * {@code ctx}, taken so no other run can claim it; null for a run no
     * agent tool started. Only links in this session's own state count, and
     * ADK puts them there only for a sub-agent's session, so a user's own run
     * never claims another run's call. Two calls of one turn both in the state
     * (an agent tool called twice at once) are told apart by request, then by
     * order; either way the run lands in its caller's trace.
     */
    private Pending claim(com.google.adk.agents.InvocationContext ctx, String root) {
        if (ctx == null || ctx.session() == null) {
            return null;
        }
        List<String> links = new ArrayList<>();
        for (Map.Entry<String, Object> entry : ctx.session().state().entrySet()) {
            if (entry.getKey().startsWith(LINK_STATE_PREFIX)) {
                links.add(entry.getKey().substring(LINK_STATE_PREFIX.length()));
            }
        }
        String chosen = null;
        for (String link : links) {
            Pending waiting = pending.get(link);
            if (waiting == null || waiting.run().ended) {
                continue;
            }
            if (chosen == null || waiting.root().equals(root)) {
                chosen = link;
                if (waiting.root().equals(root)) {
                    break;
                }
            }
        }
        return chosen == null ? null : pending.remove(chosen);
    }

    /** Pairs a tool's start with its end: the model's call id, else the call's own context. */
    private static String callKey(WeilEvent ev) {
        String id = ev.toolCallId();
        return id != null ? "call:" + id
            : "context:" + System.identityHashCode(ev.callbackContext()) + ":" + ev.toolName();
    }

    /** The arguments with the framework's call id under {@code _weil}, as Python records them. */
    private static Object withMetadata(Map<String, Object> args, String callId) {
        if (callId == null) {
            return args;
        }
        Map<String, Object> out = new LinkedHashMap<>();
        if (args != null) {
            out.putAll(args);
        } else {
            out.put("value", null);
        }
        Map<String, Object> weil = new LinkedHashMap<>();
        weil.put("framework", "adk");
        weil.put("tool_call_id", callId);
        out.put("_weil", weil);
        return out;
    }

    /** The message {@link AgentTool} starts its sub-agent with: the {@code request}, or all arguments as JSON. */
    static String childRoot(Map<String, Object> args) {
        if (args != null && args.size() == 1 && args.get("request") instanceof String request) {
            return request;
        }
        try {
            return JsonBaseModel.getMapper().writeValueAsString(args == null ? Map.of() : args);
        } catch (Exception e) {
            return String.valueOf(args);
        }
    }

    /** A call to the tracer, sent fire-and-forget: Sentinel accepts it, the chain runs it later. */
    private static Call call(String method, Map<String, Object> args) {
        return Call.to(TRACER, method).args(args).hideArgs(false).fireAndForget(true).build();
    }

    /** The user's prompt, or the run's id when the message carries no text. */
    static String root(WeilEvent ev) {
        Content message = ev.userMessage();
        List<String> texts = new ArrayList<>();
        if (message != null) {
            for (Part part : message.parts().orElse(List.of())) {
                part.text().filter(t -> !t.isBlank()).ifPresent(texts::add);
            }
        }
        if (!texts.isEmpty()) {
            return String.join("\n", texts);
        }
        return WeilAuth.canonicalJson(Map.of("invocation_id", String.valueOf(ev.invocationId())));
    }

    /** {@code value} as JSON can carry it, or its text when it cannot. */
    private static Object jsonable(Object value) {
        if (value == null) {
            return null;
        }
        try {
            return JSON.valueToTree(value);
        } catch (IllegalArgumentException e) {
            return String.valueOf(value);
        }
    }

}
