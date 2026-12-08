package com.weilliptic.weilwallet.adk;

import com.google.adk.agents.BaseAgent;
import com.google.adk.agents.InvocationContext;
import com.google.adk.tools.FunctionTool;
import com.google.adk.tools.ToolContext;

import io.reactivex.rxjava3.core.Flowable;
import io.reactivex.rxjava3.core.Single;

import net.bytebuddy.agent.ByteBuddyAgent;
import net.bytebuddy.agent.builder.AgentBuilder;
import net.bytebuddy.asm.Advice;
import net.bytebuddy.implementation.bytecode.assign.Assigner;
import net.bytebuddy.utility.JavaModule;

import java.lang.instrument.Instrumentation;
import java.lang.reflect.Method;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.WeakHashMap;
import java.util.function.Supplier;

import static net.bytebuddy.matcher.ElementMatchers.named;
import static net.bytebuddy.matcher.ElementMatchers.takesArgument;
import static net.bytebuddy.matcher.ElementMatchers.takesArguments;

/**
 * Checks {@link WeilSecured} inside ADK's {@link FunctionTool}, so a secured
 * tool is checked however it is run: by a runner without the Weil plugin, an
 * {@code AgentTool} made without plugins, a custom agent calling the tool
 * itself, or a tool wrapping it. Agent code does not change.
 *
 * <p>Installed when the first {@link WeilIdentity} is made, by adding a check
 * at the start of {@code FunctionTool.runAsync} and {@code callLive} as the
 * JVM runs them: through the instrumentation {@code -javaagent:weil-wallet.jar}
 * hands over, else by attaching to this JVM, which needs a JDK (a JRE without
 * {@code jdk.attach} cannot). {@code WEIL_SECURED_GUARD} says what happens
 * when it cannot be installed, because the JVM cannot attach to itself or
 * ADK's {@code FunctionTool} is not what this SDK expects:</p>
 *
 * <ul>
 *   <li>unset (or any other value): one warning, and the agent runs on, with
 *       {@code @WeilSecured} checked only where the Weil plugin runs;</li>
 *   <li>{@code required}: the agent does not start, so no secured tool can
 *       run unchecked;</li>
 *   <li>{@code off}: the guard is not installed at all.</li>
 * </ul>
 *
 * <p>The wallet checked is the local agent's own, as {@link PermissionGate}
 * checks: the identity its {@link WeilAgentServer} was built with, else the
 * env's ({@link Weil#identity()}) when WEIL_AGENT_KEY or WEIL_WALLET_FILE is
 * set, else the only identity this process made. With none of these, the tool
 * is refused. A tool the Weil plugin has already passed is not checked again.
 * A refused tool does not run; the model reads the refusal as its result.</p>
 */
public final class SecuredToolGuard {

    /**
     * {@code off} leaves the check to the Weil plugin alone; {@code required}
     * refuses to start when the guard cannot be installed; unset, it warns and
     * runs on.
     */
    public static final String SWITCH_ENV = "WEIL_SECURED_GUARD";

    private static final String PROBE_SERVICE = "probe.weil-secured-guard";
    private static final Map<String, Object> PROBE_REPLY = Map.of("probe", "guarded");
    private static final int MAX_APPROVALS = 10_000;

    private static volatile Instrumentation instrumentation;
    private static volatile boolean active;
    private static boolean switchedOff;
    /** Why the guard could not be installed, once it tried and could not; else null. */
    private static String unavailable;

    /** Attaches to this JVM for its instrumentation; replaced in tests. */
    static volatile Supplier<Instrumentation> attach = ByteBuddyAgent::install;
    private static final ThreadLocal<Boolean> PROBING = ThreadLocal.withInitial(() -> false);

    private static final Map<String, Boolean> APPROVED = Collections.synchronizedMap(
        new LinkedHashMap<>() {
            @Override
            protected boolean removeEldestEntry(Map.Entry<String, Boolean> eldest) {
                return size() > MAX_APPROVALS;
            }
        });
    private static final Map<BaseAgent, WeilIdentity> BOUND =
        Collections.synchronizedMap(new WeakHashMap<>());
    private static WeilIdentity onlyIdentity;
    private static int identitiesMade;

    /** Asks the chain; replaced in tests. */
    @FunctionalInterface
    interface ToolCheck {
        String refusal(WeilIdentity identity, String toolName, String service, boolean admin)
            throws Exception;
    }

    static volatile ToolCheck check = (identity, toolName, service, admin) ->
        PermissionGate.toolRefusal(identity, toolName, service, admin, sentinelHost(identity));

    private SecuredToolGuard() {}

    /** {@code -javaagent:weil-wallet.jar}. */
    public static void premain(String args, Instrumentation inst) {
        instrumentation = inst;
        install();
    }

    /** Attached to a running JVM. */
    public static void agentmain(String args, Instrumentation inst) {
        premain(args, inst);
    }

    /** Whether secured tools are checked inside {@link FunctionTool}. */
    public static boolean active() {
        return active;
    }

    /**
     * {@code "on"}, {@code "off"} ({@code WEIL_SECURED_GUARD=off}),
     * {@code "unavailable: <why>"} when it could not be installed, or
     * {@code "not started"} before the first {@link WeilIdentity}.
     */
    public static synchronized String status() {
        if (active) {
            return "on";
        }
        if (switchedOff) {
            return "off";
        }
        return unavailable != null ? "unavailable: " + unavailable : "not started";
    }

    /**
     * Add the check to {@link FunctionTool}, once: tried when the first
     * {@link WeilIdentity} is made, and not again whatever came of it.
     *
     * @throws IllegalStateException it could not be added and
     *     {@code WEIL_SECURED_GUARD=required}
     */
    public static synchronized void install() {
        if (active || switchedOff || unavailable != null) {
            return;
        }
        String mode = String.valueOf(System.getenv(SWITCH_ENV)).trim();
        if ("off".equalsIgnoreCase(mode)) {
            switchedOff = true;
            System.err.println("[weil] " + SWITCH_ENV + "=off: @WeilSecured tools are checked"
                + " only where the Weil plugin runs");
            return;
        }
        try {
            addCheck();
            active = true;
        } catch (IllegalStateException e) {
            if ("required".equalsIgnoreCase(mode)) {
                throw new IllegalStateException("[weil] " + SWITCH_ENV + "=required, but "
                    + e.getMessage() + ". Start Java with -javaagent:<path to weil-wallet.jar>"
                    + " or on a JDK.", e);
            }
            unavailable = e.getMessage();
            System.err.println("[weil] @WeilSecured is checked only where the Weil plugin runs: "
                + unavailable + ". To check it everywhere, start Java with"
                + " -javaagent:<path to weil-wallet.jar> or on a JDK; " + SWITCH_ENV
                + "=off silences this, " + SWITCH_ENV + "=required refuses to start instead.");
        }
    }

    /** Hook the check into {@link FunctionTool}, or say why it cannot be. */
    private static void addCheck() {
        requireHookPoints();
        Instrumentation inst = instrumentation;
        try {
            if (inst == null) {
                inst = attach.get();
                instrumentation = inst;
            }
        } catch (RuntimeException | LinkageError e) {
            throw new IllegalStateException(
                "this JVM cannot attach to itself (" + e.getMessage() + ")", e);
        }
        List<Throwable> errors = Collections.synchronizedList(new java.util.ArrayList<>());
        try {
            new AgentBuilder.Default()
                .disableClassFormatChanges()
                .with(AgentBuilder.RedefinitionStrategy.RETRANSFORMATION)
                .with(AgentBuilder.TypeStrategy.Default.REDEFINE)
                .with(new AgentBuilder.Listener.Adapter() {
                    @Override
                    public void onError(String typeName, ClassLoader loader, JavaModule module,
                        boolean loaded, Throwable error) {
                        errors.add(error);
                    }
                })
                .type(named(FunctionTool.class.getName()))
                .transform((builder, type, loader, module, domain) -> builder
                    .visit(Advice.to(RunAsyncCheck.class).on(named("runAsync")
                        .and(takesArguments(2)).and(takesArgument(1, ToolContext.class))))
                    .visit(Advice.to(CallLiveCheck.class).on(named("callLive")
                        .and(takesArguments(3)).and(takesArgument(1, ToolContext.class)))))
                .installOn(inst);
        } catch (RuntimeException | LinkageError e) {
            errors.add(e);
        }
        if (!errors.isEmpty() || !probe()) {
            throw new IllegalStateException("ADK's FunctionTool did not take the check"
                + (errors.isEmpty() ? "" : " (" + errors.get(0) + ")")
                + "; use the ADK version this SDK is built with");
        }
    }

    /** The ADK methods the check goes into, as this SDK expects them. */
    private static void requireHookPoints() {
        try {
            Method run = FunctionTool.class.getMethod("runAsync", Map.class, ToolContext.class);
            Method live = FunctionTool.class.getMethod(
                "callLive", Map.class, ToolContext.class, InvocationContext.class);
            if (!Single.class.equals(run.getReturnType()) || !Flowable.class.equals(live.getReturnType())) {
                throw new NoSuchMethodException("return types changed");
            }
            FunctionTool.class.getMethod("func");
        } catch (NoSuchMethodException e) {
            throw new IllegalStateException("ADK's FunctionTool changed (" + e.getMessage()
                + "); use the ADK version this SDK is built with", e);
        }
    }

    /** Runs a secured tool and confirms the check answered for it. */
    private static boolean probe() {
        PROBING.set(true);
        try {
            Map<String, Object> reply = FunctionTool.create(SecuredToolGuard.class, "probeTool")
                .runAsync(Map.of(), null).blockingGet();
            return PROBE_REPLY.equals(reply);
        } catch (RuntimeException e) {
            return false;
        } finally {
            PROBING.remove();
        }
    }

    @WeilSecured(PROBE_SERVICE)
    public static Map<String, Object> probeTool() {
        return Map.of("probe", "unguarded");
    }

    /** {@code identity} is the wallet checked for {@code agent}'s tools and its tree's. */
    static void bind(BaseAgent agent, WeilIdentity identity) {
        if (agent != null && identity != null) {
            BOUND.put(agent, identity);
        }
    }

    static synchronized void identityMade(WeilIdentity identity) {
        identitiesMade++;
        onlyIdentity = identitiesMade == 1 ? identity : null;
    }

    /** The Weil plugin passed this tool call; the check inside the tool skips it. */
    static void approved(WeilEvent ev) {
        String key = approvalKey(ev.callbackContext() instanceof ToolContext ctx ? ctx : null, ev.toolName());
        if (key != null) {
            APPROVED.put(key, Boolean.TRUE);
        }
    }

    private static String approvalKey(ToolContext ctx, String toolName) {
        if (ctx == null || ctx.functionCallId().isEmpty()) {
            return null;
        }
        return ctx.invocationId() + "\n" + ctx.functionCallId().get() + "\n" + toolName;
    }

    /**
     * The refusal a secured tool returns instead of running, or null to let
     * it run. Called from inside {@link FunctionTool}; not for agent code.
     */
    public static Map<String, Object> refusal(Object tool, Object context) {
        if (!(tool instanceof FunctionTool function)) {
            return null;
        }
        Method method = function.func();
        WeilSecured secured = method == null ? null : method.getAnnotation(WeilSecured.class);
        if (secured == null) {
            return null;
        }
        if (PROBE_SERVICE.equals(secured.value()) && PROBING.get()) {
            return PROBE_REPLY;
        }
        ToolContext ctx = context instanceof ToolContext toolContext ? toolContext : null;
        String key = approvalKey(ctx, function.name());
        if (key != null && APPROVED.remove(key) != null) {
            return null;
        }
        String name = function.name();
        try {
            WeilIdentity identity = identityFor(ctx);
            if (identity == null) {
                return refused("Permission denied: no Weil wallet to check for " + name
                    + ". Set WEIL_AGENT_KEY or WEIL_WALLET_FILE.");
            }
            String message = check.refusal(identity, name, secured.value(), secured.admin());
            return message == null ? null : refused(message);
        } catch (Exception e) {
            return refused("Permission check failed for " + name + ": " + e.getMessage());
        }
    }

    private static Map<String, Object> refused(String message) {
        System.err.println("[weil] refused " + message);
        return Map.of("error", message);
    }

    private static WeilIdentity identityFor(ToolContext ctx) {
        if (ctx != null) {
            BaseAgent agent = ctx.invocationContext().agent();
            for (BaseAgent a = agent; a != null; a = a.parentAgent()) {
                WeilIdentity bound = BOUND.get(a);
                if (bound != null) {
                    return bound;
                }
            }
        }
        if (envWallet()) {
            return Weil.identity();
        }
        synchronized (SecuredToolGuard.class) {
            return onlyIdentity;
        }
    }

    private static boolean envWallet() {
        String key = System.getenv("WEIL_AGENT_KEY");
        String file = System.getenv("WEIL_WALLET_FILE");
        return (key != null && !key.isBlank()) || (file != null && !file.isBlank());
    }

    private static String sentinelHost(WeilIdentity identity) {
        String host = identity.sentinelHost();
        return host != null && !host.isBlank() ? host : System.getenv("SENTINEL_HOST");
    }

    /** Inlined at the start of {@code FunctionTool.runAsync}. */
    static final class RunAsyncCheck {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        static Map<String, Object> enter(@Advice.This Object tool, @Advice.Argument(1) Object ctx) {
            return SecuredToolGuard.refusal(tool, ctx);
        }

        @Advice.OnMethodExit
        static void exit(
            @Advice.Enter Map<String, Object> refusal,
            @Advice.Return(readOnly = false, typing = Assigner.Typing.DYNAMIC) Object result) {
            if (refusal != null) {
                result = Single.just(refusal);
            }
        }
    }

    /** Inlined at the start of {@code FunctionTool.callLive}. */
    static final class CallLiveCheck {
        @Advice.OnMethodEnter(skipOn = Advice.OnNonDefaultValue.class)
        static Map<String, Object> enter(@Advice.This Object tool, @Advice.Argument(1) Object ctx) {
            return SecuredToolGuard.refusal(tool, ctx);
        }

        @Advice.OnMethodExit
        static void exit(
            @Advice.Enter Map<String, Object> refusal,
            @Advice.Return(readOnly = false, typing = Assigner.Typing.DYNAMIC) Object result) {
            if (refusal != null) {
                result = Flowable.just(refusal);
            }
        }
    }
}
