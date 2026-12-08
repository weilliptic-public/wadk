package com.weilliptic.weilwallet;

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

import java.util.ArrayList;
import java.util.Deque;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ConcurrentLinkedDeque;

/**
 * One trace per agent run on the {@code weilchain::weil} applet, as the
 * Python SDK's {@code weil_ai.tracer} keeps it: the user's prompt as the
 * root, then every tool call as a node with its arguments and result,
 * published as one entry on the organisation's {@code audits} topic when the
 * run ends.
 *
 * <p>The trace is a graph, not a list. Each node is the applet's
 * {@code TraceEvent}, {@code {id, parent_id, event_type, content}}, and
 * {@code parent_id} says what it follows: null for the prompt itself.
 * Tools the model asks for in one response are siblings under the same
 * parent, whether ADK runs them one after another or in parallel; a tool the
 * model asks for later follows the last tool that finished before it.</p>
 *
 * <ol>
 *   <li><b>Run start</b> ({@link Hook#USER_MESSAGE}): a new trace id, and
 *       {@code add_trace(trace_id, root, [])} with the user's message as the
 *       root. The applet records the signing wallet as the trace's invoker.</li>
 *   <li><b>Each model response</b> ({@link Hook#AFTER_MODEL}): the tools it
 *       asks for will hang off the last tool that finished, or off the
 *       prompt when none has.</li>
 *   <li><b>Each tool</b> ({@link Hook#BEFORE_TOOL}, then {@link Hook#AFTER_TOOL}):
 *       a node id and parent before it runs, then {@code build_trace(trace_id,
 *       event)} after, with {@code event_type} {@code tool_call} and
 *       {@code content} {@code {"args", "result", "tool"}} as Python's
 *       {@code json.dumps(..., sort_keys=True)} writes it. The arguments carry
 *       {@code "_weil": {"framework": "adk", "tool_call_id": ...}}. After the
 *       tool, so its result is in the trace; a refused tool's refusal is its
 *       result.</li>
 *   <li><b>Run end</b> ({@link Hook#AFTER_RUN}, or {@link Hook#RUN_ERROR}):
 *       {@code index_trace} for similarity search, then the trace this run
 *       kept in memory as it sent its nodes published to
 *       {@code publisher::<org>} on topic {@code audits}, with no
 *       {@code get_trace} to read it back.</li>
 * </ol>
 *
 * <p>Sub-agents an agent transfers to run inside the same run, so they add
 * to its trace. A sub-agent behind an {@link AgentTool} that is handed the
 * plugin runs as a run of its own; like Python's nested trace, it adds a
 * {@code subtrace} node, {@code {"root": request}}, under the tool call that
 * started it, and its tools follow that node in the same trace. Every step
 * is best effort: a failure is reported through the plugin's {@code onError}
 * and never stops the agent.</p>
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

    /** One run: its own trace, or a part of another run's when an {@link AgentTool} started it. */
    private static final class Run {
        /** The run whose trace this is: this run, unless an {@link AgentTool} started it. */
        final Run owner;
        final String traceId;
        final String root;
        volatile boolean started;

        // Guarded by owner.
        /** The events sent, kept in memory so the run's end need not call get_trace. */
        final List<Map<String, Object>> trace = new ArrayList<>();
        /** The last node this run finished, which the model's next tools follow. */
        String last;
        /** The parent of the tools the model asked for in its latest response. */
        String turnParent;
        final Map<String, Node> calls = new HashMap<>();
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
            this.joined = false;
            this.joinedParent = null;
        }

        /** A run that adds to {@code owner}'s trace, its tools following {@code base}. */
        Run(Run owner, String root, String base) {
            this.owner = owner;
            this.traceId = owner.traceId;
            this.root = root;
            this.last = base;
            this.turnParent = base;
            this.joined = owner.joined;
            this.joinedParent = null;
        }

        /**
         * A served run that adds to the remote caller's trace {@code traceId},
         * under the caller's node {@code joinedParent}, its tools following {@code base}.
         */
        Run(String traceId, String root, String base, String joinedParent) {
            this.owner = this;
            this.traceId = traceId;
            this.root = root;
            this.last = base;
            this.turnParent = base;
            this.joined = true;
            this.joinedParent = joinedParent;
        }

        boolean ownsTrace() {
            return owner == this;
        }
    }

    /** A tool call's node, decided before the tool runs. */
    private record Node(String id, String parentId, Pending child) {}

    /** An {@link AgentTool} call whose sub-agent run has not started yet. */
    private record Pending(String root, Run run, String parentId) {}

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
    /** {@link AgentTool} calls in flight, by the request their sub-agent will start with. */
    private final Map<String, Deque<Pending>> pending = new ConcurrentHashMap<>();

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
                parent = node != null ? node.id() : run.last;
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
                parent = node != null ? node.id() : run.turnParent;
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
                .build(ev -> {
                    turn(ev);
                    return null;
                })
                .done(),
            WeilAction.named("trace:tool-start").on(Hook.BEFORE_TOOL).nonBlocking()
                .build(ev -> {
                    beforeTool(ev);
                    return null;
                })
                .done(),
            WeilAction.named("trace:tool").on(Hook.AFTER_TOOL, Hook.TOOL_ERROR).nonBlocking()
                .build(this::afterTool)
                .done(),
            WeilAction.named("trace:remote-agent-start").on(Hook.BEFORE_AGENT).nonBlocking()
                .build(ev -> {
                    beforeRemoteAgent(ev);
                    return null;
                })
                .done(),
            WeilAction.named("trace:remote-agent").on(Hook.AFTER_AGENT).nonBlocking()
                .build(this::afterRemoteAgent)
                .done(),
            WeilAction.named("trace:index").on(Hook.AFTER_RUN, Hook.RUN_ERROR).nonBlocking()
                .build(this::index)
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
        Pending parent = claim(root);
        if (parent != null) {
            return startChild(runId, root, parent, ev);
        }
        Map<String, Object> remote = WeilAgentServer.callerTrace(invocationContext(ev));
        if (remote != null) {
            return startJoined(runId, root, remote, ev);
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

    /**
     * A served run whose A2A caller sent its trace: a {@code subtrace} node in
     * that trace, under the caller's node, naming this agent's wallet, since
     * the applet does not record who wrote a node. No {@code add_trace}: the
     * trace exists, and {@code add_trace} would replace it.
     */
    private Call startJoined(String runId, String root, Map<String, Object> remote, WeilEvent ev) {
        String nodeId = UUID.randomUUID().toString();
        Run run = new Run((String) remote.get("trace_id"), root, nodeId, (String) remote.get("parent_id"));
        if (runs.putIfAbsent(runId, run) != null) {
            return null;
        }
        run.started = true;
        Map<String, Object> content = new LinkedHashMap<>();
        content.put("root", root);
        putWho(content, ev);
        return addNode(run, node(nodeId, (String) remote.get("parent_id"), "subtrace", content));
    }

    private static com.google.adk.agents.InvocationContext invocationContext(WeilEvent ev) {
        if (ev.invocationContext() != null) {
            return ev.invocationContext();
        }
        return ev.callbackContext() != null ? ev.callbackContext().invocationContext() : null;
    }

    /** A sub-agent run behind an {@link AgentTool}: a {@code subtrace} node in its caller's trace. */
    private Call startChild(String runId, String root, Pending parent, WeilEvent ev) {
        Run owner = parent.run().owner;
        // A sub-agent asked the trace's own question adds no node, as in Python.
        if (root.equals(owner.root)) {
            runs.putIfAbsent(runId, new Run(owner, root, parent.parentId()));
            return null;
        }
        String nodeId = UUID.randomUUID().toString();
        if (runs.putIfAbsent(runId, new Run(owner, root, nodeId)) != null) {
            return null;
        }
        Map<String, Object> content = new LinkedHashMap<>();
        content.put("root", root);
        putWho(content, ev);
        return addNode(owner, node(nodeId, parent.parentId(), "subtrace", content));
    }

    private void turn(WeilEvent ev) {
        Run run = run(ev);
        if (run == null) {
            return;
        }
        synchronized (run.owner) {
            run.turnParent = run.last;
        }
    }

    private void beforeTool(WeilEvent ev) {
        Run run = run(ev);
        if (run == null || !run.owner.started) {
            return;
        }
        Pending child = null;
        String id = UUID.randomUUID().toString();
        synchronized (run.owner) {
            if (ev.tool() instanceof AgentTool) {
                child = new Pending(childRoot(ev.toolArgs()), run, id);
            }
            run.calls.put(callKey(ev), new Node(id, run.turnParent, child));
        }
        if (child != null) {
            pending.computeIfAbsent(child.root(), k -> new ConcurrentLinkedDeque<>()).add(child);
        }
    }

    private Call afterTool(WeilEvent ev) {
        Run run = run(ev);
        if (run == null || !run.owner.started) {
            return null;
        }
        Node node;
        synchronized (run.owner) {
            node = run.calls.remove(callKey(ev));
            if (node == null) {
                // A tool refused before this trace saw it start.
                node = new Node(UUID.randomUUID().toString(), run.turnParent, null);
            }
            if (ev.hook() == Hook.AFTER_TOOL) {
                run.last = node.id();
            }
        }
        if (node.child() != null) {
            Deque<Pending> waiting = pending.get(node.child().root());
            if (waiting != null) {
                waiting.remove(node.child());
            }
        }
        if (ev.hook() != Hook.AFTER_TOOL) {
            return null; // a failed tool ends the run, which publishes what it has
        }
        Map<String, Object> content = new LinkedHashMap<>();
        content.put("tool", ev.toolName());
        content.put("args", jsonable(withMetadata(ev.toolArgs(), ev.toolCallId())));
        content.put("result", jsonable(ev.toolResult()));
        putWho(content, ev);
        return addNode(run.owner, node(node.id(), node.parentId(), "tool_call", content));
    }

    /**
     * A hand-over to a remote agent starts: its node is decided now, after
     * the transfer that led to it, so the call can name it as the parent the
     * remote agent's run hangs under.
     */
    private void beforeRemoteAgent(WeilEvent ev) {
        if (!(ev.agent() instanceof WeilRemoteAgent)) {
            return;
        }
        Run run = run(ev);
        if (run == null || !run.owner.started) {
            return;
        }
        synchronized (run.owner) {
            run.calls.put(agentKey(ev.agent().name()),
                new Node(UUID.randomUUID().toString(), run.last, null));
        }
    }

    /** The hand-over ends: its node, with the remote agent's reply as the result. */
    private Call afterRemoteAgent(WeilEvent ev) {
        if (!(ev.agent() instanceof WeilRemoteAgent)) {
            return null;
        }
        Run run = run(ev);
        if (run == null || !run.owner.started) {
            return null;
        }
        String name = ev.agent().name();
        Node node;
        synchronized (run.owner) {
            node = run.calls.remove(agentKey(name));
            if (node == null) {
                return null;
            }
            run.last = node.id();
        }
        Map<String, Object> content = new LinkedHashMap<>();
        content.put("remote_agent", name);
        content.put("result", reply(invocationContext(ev), name));
        // Taken by the agent that handed over, which this event is not about.
        com.google.adk.agents.BaseAgent caller = ev.agent().parentAgent();
        if (caller != null) {
            content.put("agent", caller.name());
        }
        if (ev.identity() != null) {
            content.put("wallet", ev.identity().address());
        }
        return addNode(run.owner, node(node.id(), node.parentId(), "remote_agent", content));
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

    /** {@code index_trace} for a run's own trace, once, at its end; the publish follows it. */
    private Call index(WeilEvent ev) {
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
        return call("index_trace", Map.of("trace_id", run.traceId));
    }

    /**
     * A run's own trace, at its end: the copy kept in memory, published on
     * {@link #TOPIC} after the {@code index_trace} the index action sent.
     */
    private Call publish(WeilEvent ev) {
        Run run = ev.invocationId() == null ? null : runs.remove(ev.invocationId());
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

    /** The oldest {@link AgentTool} call waiting for a sub-agent run that starts with {@code root}. */
    private Pending claim(String root) {
        Deque<Pending> waiting = pending.get(root);
        return waiting == null ? null : waiting.pollFirst();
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
