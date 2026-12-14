"""Google ADK integration for Weil agent identity, A2A signing, and audit."""

from __future__ import annotations

import asyncio
import inspect
import json
import logging
import time
import uuid
from dataclasses import dataclass, field
from functools import wraps
from typing import Any, Optional

from weil_wallet.errors import WalletNotPermittedError

from .agents.weil import (
    _as_weil_agent,
    _audit,
    _caller_wallet,
    _has_own_identity,
    _inner,
    _now_iso,
    _own_wallet,
    _short_hash,
)
from .auth import (
    MAX_TIMESTAMP_AGE_SECONDS,
    _body_sha256,
    full_address_from_headers,
    trace_context_from_headers,
    verify_weil_request,
)
from .mcp import (
    _secured_tool_info,
    reset_current_wallet_addr,
    set_current_wallet_addr,
    _granting_purpose,
)
from . import tracer
from .memory import append_unique_tools, make_adk_pensieve_tools
from .tracer import (
    TRACE_REPLY_KEY,
    append_trace_events,
    attach_trace_context,
    current_trace_context,
    finish_trace,
    joined_trace_events,
)
from .usage import adk_token_usage, adk_usage_metadata


_SECURE_A2A_ATTR = "__weil_secure_a2a__"

# Purposes accepted by the inbound A2A service gate.
_EXECUTION_PURPOSE = "Execution"
_MANAGEMENT_PURPOSE = "Management"

# Auth headers build_auth_headers() sets; all four are required to verify.
_REQUIRED_AUTH_HEADERS = ("x-wallet-address", "x-signature", "x-message", "x-timestamp")


def setup_secure_a2a(
    agent: Any,
    *,
    service: Optional[str] = None,
    audit: bool = True,
    verify_signature: bool = True,
) -> Any:
    """Patch an ADK agent tree with Weil A2A signing and audit hooks.

    Serving agents use *service* as the permission gate on inbound A2A calls;
    calling/root agents usually omit it. Remote sub-agents are patched with
    outbound interceptors that sign each A2A message with this agent's wallet.

    When *service* is set, the inbound caller is checked at the middleware.
    Inside the tree, secured tools authorize as the acting agent, and audit
    records use that agent's wallet; ``caller_wallet`` records who invoked it.
    """

    weil_agent = _as_weil_agent(agent, "setup_secure_a2a()")
    inner = _inner(agent)
    config = {
        "service": service,
        "audit": audit,
        "verify_signature": verify_signature,
    }
    setattr(inner, _SECURE_A2A_ATTR, config)
    _compose_agent_callbacks(weil_agent, inner, service=service, audit=audit)
    _secure_sub_agents(weil_agent, inner, audit=audit)

    return agent


def setup_pensieve_tools(agent: Any) -> Any:
    """Install Pensieve memory tools on an ADK agent.

    Tools already present on the agent are left untouched.
    """
    owner = _as_weil_agent(agent, "setup_pensieve_tools()")
    inner = _inner(agent)
    if _looks_like_remote_a2a_agent(inner):
        return agent
    tools = append_unique_tools(
        getattr(inner, "tools", None) or [],
        make_adk_pensieve_tools(owner),
    )
    try:
        setattr(inner, "tools", tools)
    except Exception:
        if hasattr(inner, "model_copy"):
            updated = inner.model_copy(update={"tools": tools})
            inner.__dict__.update(updated.__dict__)
    return agent


def _secure_sub_agents(parent: Any, agent: Any, *, audit: bool) -> None:
    """Patch an agent's sub-agents recursively.

    Remote A2A calls are signed by *parent*, the nearest enclosing agent with
    a wallet. Local sub-agents use their own proxy's wallet when available;
    otherwise they inherit *parent*'s wallet for tool authorization and audits.
    """
    for sub_agent in _sub_agents(agent):
        # ADK stores the unwrapped agent; recover its proxy (and wallet).
        sub_agent = getattr(sub_agent, "__weil_agent__", sub_agent)
        sub = _inner(sub_agent)
        if _looks_like_remote_a2a_agent(sub):
            _patch_remote_agent(owner=parent, remote_agent=sub, audit=audit)
            continue
        # The agent whose wallet signs this sub-agent's audit records and
        # authorizes its tools: its own if it has one, else its enclosing agent's.
        acting = sub_agent if _has_own_identity(sub_agent) else parent
        # A nested local invocation is not an inbound HTTP request, so pass
        # the enclosing agent explicitly for caller attribution in its audits.
        caller_parent = parent if acting is not parent else None

        if not _secure_config(sub):
            _compose_agent_callbacks(
                acting, sub, service=None, audit=audit, parent=caller_parent
            )
        _secure_sub_agents(acting, sub, audit=audit)


def secure_a2a_app(
    app: Any,
    agent: Any,
    *,
    service: Optional[str] = None,
    audit: bool = True,
) -> Any:
    """Add inbound Weil verification middleware to a Starlette A2A app."""

    weil_agent = _as_weil_agent(agent, "setup_secure_a2a()")
    config = _secure_config(_inner(agent))
    resolved_service = service or config.get("service")
    verify_signature = config.get("verify_signature", True)

    app.add_middleware(
        WeilA2AMiddleware,
        agent=weil_agent,
        service=resolved_service,
        audit=audit,
        verify_signature=verify_signature,
    )
    return app


def to_secure_a2a(agent: Any, **kwargs: Any) -> Any:
    """Convert a Weil-wrapped ADK agent to A2A and secure the resulting app.

    Pass ``app=agent.app(...)`` to serve the A2A app from that configured ADK
    ``App`` (e.g. with ``resumability_config``); it cannot be combined with ``runner``.
    """

    try:
        from google.adk.a2a.executor.a2a_agent_executor import A2aAgentExecutor
        from google.adk.a2a.executor.config import A2aAgentExecutorConfig, ExecuteInterceptor
        from google.adk.a2a.utils.agent_to_a2a import to_a2a
    except ImportError as exc:
        raise ImportError(
            "google-adk is required for to_secure_a2a(); install google-adk first"
        ) from exc

    if not _secure_config(_inner(agent)):
        setup_secure_a2a(agent)
    custom_factory = kwargs.get("agent_executor_factory")
    adk_app = kwargs.pop("app", None)
    if adk_app is not None and kwargs.get("runner") is not None:
        raise ValueError("pass either app= or runner=, not both")
    if adk_app is not None and adk_app.root_agent is not _inner(agent):
        raise ValueError("app= was built for a different agent than the one being served")
    # ADK builds its own Runner unless given one; the trace plugin must be on it.
    if kwargs.get("runner") is None:
        kwargs["runner"] = _runner_for(adk_app or make_app(agent))

    def create_executor(runner: Any) -> Any:
        if custom_factory is None:
            return A2aAgentExecutor(
                runner=runner,
                config=A2aAgentExecutorConfig(
                    execute_interceptors=[ExecuteInterceptor(after_agent=_add_trace_reply)]
                ),
            )

        executor = custom_factory(runner)
        if not isinstance(executor, A2aAgentExecutor):
            return executor
        # ADK has no public API for adding a hook to an already created executor.
        config = executor._config
        hooks = config.execute_interceptors or []
        if not any(hook.after_agent is _add_trace_reply for hook in hooks):
            # ADK runs after_agent hooks in reverse order. Attach the trace last.
            config.execute_interceptors = [
                ExecuteInterceptor(after_agent=_add_trace_reply),
                *hooks,
            ]
        return executor

    kwargs["agent_executor_factory"] = create_executor
    app = to_a2a(_inner(agent), **kwargs)
    return secure_a2a_app(app, agent)


def make_app(
    agent: Any,
    *,
    name: Optional[str] = None,
    plugins: Optional[list] = None,
    events_compaction_config: Any = None,
    context_cache_config: Any = None,
    resumability_config: Any = None,
) -> Any:
    """An ADK ``App`` for a Weil-wrapped agent, with the Weil trace plugin attached.

    ADK reports when a run ends only to Runner plugins, so tracing needs this
    plugin on the Runner. Use the result with ``adk run`` / ``adk web`` (expose
    it as ``app`` in the agent module) or ``Runner(app=app, ...)``.
    ``to_secure_a2a`` does this itself; a Runner you pass to it needs the
    plugin added yourself.

    The options are those of ADK's ``App`` (minus ``root_agent``): ``name``
    defaults to the agent's name, and extra ``plugins`` run after the Weil trace
    plugin.
    """
    from google.adk.apps import App

    weil_agent = _as_weil_agent(agent, "make_app()")
    inner = _inner(agent)
    if not _secure_config(inner):
        setup_secure_a2a(agent)
    return App(
        name=name or inner.name,
        root_agent=inner,
        plugins=[WeilTracePlugin(weil_agent), *(plugins or [])],
        events_compaction_config=events_compaction_config,
        context_cache_config=context_cache_config,
        resumability_config=resumability_config,
    )


def _runner_for(app: Any) -> Any:
    """The Runner ADK's ``to_a2a`` would have built, around *app*."""
    from google.adk.auth.credential_service.in_memory_credential_service import (
        InMemoryCredentialService,
    )
    from google.adk.runners import InMemoryRunner

    runner = InMemoryRunner(app=app)
    runner.credential_service = InMemoryCredentialService()
    return runner


# --- Run-level tracing -------------------------------------------------------
# One ADK ``Runner.run_async`` call is one trace. The plugin records every agent
# run and tool call as it happens and publishes the trace once from ADK's run-level
# hooks, which fire for any topology (tools, AgentTool, local/remote sub_agents,
# transfers, workflow agents); agent-level callbacks do not (ADK skips
# ``after_agent_callback`` for an agent that transferred). Parents come from ADK's
# own ids, not ContextVars; ContextVars are set only around a tool call so
# frameworks running inside it nest under that tool. The outermost run owns the
# trace and publishes it; runs inside an existing trace join it. Tracing is
# best-effort and never reaches the agent.

try:
    from google.adk.plugins.base_plugin import BasePlugin as _BasePlugin
except ImportError:  # google-adk is optional; the plugin is only built with it
    _BasePlugin = object

_TRACE_PLUGIN = "weil_trace"
log = logging.getLogger(__name__)


@dataclass
class _TraceRun:
    """One invocation's bookkeeping. Runs of one trace share ``state``."""

    state: tracer.TraceState
    owns: bool
    prompt: Optional[str]
    # Parent of the invocation's root agent (None for the trace owner).
    anchor: Optional[str]
    # Running agent name -> its latest node, which its next child follows.
    last: dict[str, str] = field(default_factory=dict)
    # function_call_id -> (node_id, parent_id, context handle, tool name, args).
    tools: dict[str, tuple] = field(default_factory=dict)
    # The transfer_to_agent node whose target agent has not started yet.
    transfer: Optional[str] = None
    # (task, callback) that finishes the run if its task is cancelled.
    watch: Optional[tuple] = None


_RUNS: dict[str, _TraceRun] = {}


def _trace_safe(hook: Any) -> Any:
    """Tracing must never break the run, and ADK raises plugin errors into it."""

    @wraps(hook)
    async def wrapper(*args: Any, **kwargs: Any) -> None:
        try:
            await hook(*args, **kwargs)
        except Exception as exc:
            log.warning("weil trace failed: %s: %s", type(exc).__name__, exc)

    return wrapper


class WeilTracePlugin(_BasePlugin):
    """Records an ADK run as a Weil trace and publishes it when the run ends.

    Args:
        owner: The Weil agent whose wallet writes and publishes the trace.
    """

    def __init__(self, owner: Any) -> None:
        super().__init__(name=_TRACE_PLUGIN)
        self._owner = owner

    @_trace_safe
    async def before_run_callback(self, *, invocation_context: Any) -> None:
        parts = getattr(invocation_context.user_content, "parts", None) or []
        prompt = "\n".join(p.text for p in parts if p.text) or None
        joined = tracer.current_state()
        if joined is not None:
            anchor = (tracer.current_trace_context() or {}).get("parent_id")
            run = _TraceRun(joined, False, prompt, anchor)
        else:
            state = tracer.TraceState(
                trace_id=str(uuid.uuid4()), root=prompt or invocation_context.invocation_id
            )
            try:
                await tracer.initialize_trace(self._owner, state)
            except Exception as exc:
                state.last_error = f"{type(exc).__name__}: {exc}"
            run = _TraceRun(state, True, prompt, None)
        _RUNS[invocation_context.invocation_id] = run
        # ADK skips after_run and on_run_error when the run is cancelled (a client
        # disconnect), so finish the run when its task ends instead.
        if task := asyncio.current_task():
            finish = lambda _: asyncio.ensure_future(
                self.after_run_callback(invocation_context=invocation_context)
            )
            task.add_done_callback(finish)
            run.watch = (task, finish)

    @_trace_safe
    async def after_run_callback(self, *, invocation_context: Any) -> None:
        run = _RUNS.pop(invocation_context.invocation_id, None)
        if run is None:
            return
        if run.watch:
            run.watch[0].remove_done_callback(run.watch[1])
        for _, _, handle, _, _ in run.tools.values():  # tools that never reported back
            tracer.release_trace_context(handle)
        if run.owns:
            await tracer._finish_initialized_trace(self._owner, run.state)

    async def on_run_error_callback(self, *, invocation_context: Any, error: Exception) -> None:
        await self.after_run_callback(invocation_context=invocation_context)

    @_trace_safe
    async def before_agent_callback(self, *, agent: Any, callback_context: Any) -> None:
        run = _RUNS.get(callback_context.invocation_id)
        if run is None:
            return
        if run.transfer is not None:
            parent_id, run.transfer = run.transfer, None
        else:
            parent_id = run.last.get(getattr(agent.parent_agent, "name", None), run.anchor)
        node_id = str(uuid.uuid4())
        content = {"agent": agent.name, "root": run.prompt}
        await self._emit(
            run,
            tracer.serialize_trace_node("subtrace", content, event_id=node_id, parent_id=parent_id),
        )
        run.last[agent.name] = node_id

    @_trace_safe
    async def after_agent_callback(self, *, agent: Any, callback_context: Any) -> None:
        run = _RUNS.get(callback_context.invocation_id)
        node_id = run.last.pop(agent.name, None) if run else None
        parent = getattr(agent.parent_agent, "name", None)
        if node_id is not None and parent in run.last:
            run.last[parent] = node_id

    @_trace_safe
    async def before_tool_callback(
        self, *, tool: Any, tool_args: dict[str, Any], tool_context: Any
    ) -> None:
        run = _RUNS.get(tool_context.invocation_id)
        if run is None:
            return
        node_id = str(uuid.uuid4())
        # Anything running inside the tool (a nested runner, another framework,
        # a remote Weil call) attaches under this tool's node.
        handle = tracer.resume_trace(self._owner, run.state, node_id)
        parent_id = run.last.get(tool_context.agent_name, run.anchor)
        call = (node_id, parent_id, handle, tool.name, tool_args)
        run.tools[tool_context.function_call_id] = call

    @_trace_safe
    async def after_tool_callback(
        self, *, tool: Any, tool_args: dict[str, Any], tool_context: Any, result: Any
    ) -> None:
        run = _RUNS.get(tool_context.invocation_id)
        opened = run.tools.pop(tool_context.function_call_id, None) if run else None
        if opened is None:
            return
        node_id, parent_id, handle, name, args = opened
        tracer.release_trace_context(handle)
        args = {
            **(args or {}),
            "_weil": {"framework": "adk", "tool_call_id": tool_context.function_call_id},
        }
        event = tracer.serialize_tool_call(
            name, args, result, event_id=node_id, parent_id=parent_id
        )
        await self._emit(run, event)
        run.last[tool_context.agent_name] = node_id
        if tool_context.actions.transfer_to_agent:
            run.transfer = node_id

    async def on_tool_error_callback(
        self, *, tool: Any, tool_args: dict[str, Any], tool_context: Any, error: Exception
    ) -> None:
        await self.after_tool_callback(
            tool=tool,
            tool_args=tool_args,
            tool_context=tool_context,
            result={"error": f"{type(error).__name__}: {error}"},
        )

    async def _emit(self, run: _TraceRun, event: str) -> None:
        """Record an event in memory and, once the trace exists, on the contract."""
        state = run.state
        state.trace.append(event)
        if not state.initialized:
            return
        state.write_lock = state.write_lock or asyncio.Lock()
        async with state.write_lock:
            try:
                await tracer.build_trace(self._owner, state, event)
            except Exception as exc:
                state.last_error = f"{type(exc).__name__}: {exc}"


class WeilA2AMiddleware:
    """ASGI middleware that verifies Weil-signed A2A POST requests."""

    def __init__(
        self,
        app: Any,
        *,
        agent: Any,
        service: Optional[str] = None,
        audit: bool = True,
        verify_signature: bool = True,
    ) -> None:
        self.app = app
        self.agent = agent
        self.service = service
        self.audit = audit
        self.verify_signature = verify_signature

    async def __call__(self, scope: dict, receive: Any, send: Any) -> None:
        if scope.get("type") != "http" or scope.get("method") != "POST":
            await self.app(scope, receive, send)
            return

        body = await _read_body(receive)
        headers = _headers_from_scope(scope)
        wallet_addr = headers.get("x-wallet-address", "")

        signed_payload = _signed_payload_from_http_body(body)
        # Request shape and correlation ids only -- never message parts, which
        # carry user content that has no business on an immutable audit log.
        request = _request_context(scope, body, signed_payload)
        serving = _serving_agent_context(self.agent)

        # A request with no caller identity is rejected even when signature
        # verification is off, so no run ever starts without a named caller.
        if not wallet_addr or (
            self.verify_signature and not verify_weil_request(headers, signed_payload)
        ):
            if self.audit:
                await _audit(
                    self.agent,
                    "a2a.verify.failed",
                    outcome="rejected",
                    status=401,
                    stage="verify",
                    wallet=wallet_addr or None,
                    service=self.service,
                    **_verify_failure_context(headers, signed_payload),
                    **request,
                    **serving,
                )
            await _send_plain(
                send,
                401,
                "Wallet address verification failed for wallet "
                f"{wallet_addr or '<missing X-Wallet-Address>'!r}",
            )
            return

        # Identity lookups key on the canonical address (pod counter + key
        # hash), which the client signs. Older clients omit it; fall back to
        # the key-derived form.
        canonical_addr = full_address_from_headers(headers)
        caller = {
            "wallet": canonical_addr or wallet_addr or None,
            # Kept separate so a denial can be traced to the exact header the
            # caller sent when it differs from the signed canonical address.
            "wallet_header": wallet_addr if canonical_addr else None,
            "wallet_source": ("signed_canonical" if canonical_addr else "header")
            if (canonical_addr or wallet_addr)
            else None,
        }
        wallet_addr = canonical_addr or wallet_addr

        granted = None
        if self.service:
            check = {
                "service": self.service,
                "permission_check": "secured.key_has_purpose",
                "required_purposes": [_EXECUTION_PURPOSE, _MANAGEMENT_PURPOSE],
                "sentinel_host": getattr(self.agent, "_sentinel_host", None),
            }
            started = time.monotonic()
            try:
                granted = await _granting_purpose(
                    wallet_addr,
                    self.service,
                    purposes=(_EXECUTION_PURPOSE, _MANAGEMENT_PURPOSE),
                    sentinel_host=getattr(self.agent, "_sentinel_host"),
                    verify=getattr(self.agent, "_verify"),
                )
            except Exception as exc:
                if self.audit:
                    await _audit(
                        self.agent,
                        "a2a.permission.error",
                        outcome="error",
                        status=403,
                        stage="permission",
                        reason="secured permission check could not be completed",
                        error=str(exc),
                        error_type=type(exc).__name__,
                        check_ms=_elapsed_ms(started),
                        **caller,
                        **check,
                        **request,
                        **serving,
                    )
                await _send_plain(
                    send,
                    403,
                    f"Wallet {wallet_addr or '<unknown>'!r} failed the secured "
                    f"permission check for service {self.service!r}: {exc}",
                )
                return
            if granted is None:
                exc = WalletNotPermittedError(wallet_addr, self.service)
                if self.audit:
                    await _audit(
                        self.agent,
                        "a2a.permission.denied",
                        outcome="denied",
                        status=403,
                        stage="permission",
                        reason=(
                            f"wallet holds neither the {_EXECUTION_PURPOSE} nor the "
                            f"{_MANAGEMENT_PURPOSE} purpose on service {self.service}"
                        ),
                        check_ms=_elapsed_ms(started),
                        **caller,
                        **check,
                        **request,
                        **serving,
                    )
                await _send_plain(send, 403, str(exc))
                return

        if self.audit:
            await _audit(
                self.agent,
                "a2a.request.accepted",
                outcome="accepted",
                status=200,
                service=self.service,
                # The purpose that granted access (None when no service gate).
                purpose=granted,
                verified=self.verify_signature,
                permission_checked=bool(self.service),
                **caller,
                **request,
                **serving,
            )
        tokens = set_current_wallet_addr(
            wallet_addr,
            mode="adk",
            sentinel_host=getattr(self.agent, "_sentinel_host"),
            verify=getattr(self.agent, "_verify"),
        )
        trace_context = trace_context_from_headers(headers)
        trace = None
        try:
            if trace_context is not None:
                trace = attach_trace_context(
                    self.agent,
                    trace_context["trace_id"],
                    trace_context.get("parent_id"),
                )
            await self.app(scope, _replay_body(body), send)
        finally:
            if trace is not None:
                try:
                    await finish_trace(trace)
                except Exception:
                    pass
            reset_current_wallet_addr(tokens)


def _patch_remote_agent(*, owner: Any, remote_agent: Any, audit: bool) -> None:
    if not _looks_like_remote_a2a_agent(remote_agent):
        return

    try:
        from google.adk.a2a.agent.config import RequestInterceptor
    except ImportError:
        return

    target = _remote_target_context(remote_agent)

    async def before_request(ctx: Any, a2a_request: Any, parameters: Any) -> tuple[Any, Any]:
        request_payload = _model_to_data(a2a_request)
        run = _RUNS.get(ctx.invocation_id)
        # The remote run attaches under the calling agent's own node.
        trace_context = (
            current_trace_context(run.state, run.last.get(ctx.agent.name) or run.anchor)
            if run
            else current_trace_context()
        )
        headers = await owner.aget_auth_headers(body=request_payload, trace_context=trace_context)
        _add_request_headers(parameters, headers)
        if audit:
            await _audit(
                owner,
                "a2a.request.signed",
                direction="outbound",
                wallet=_own_wallet(owner),
                signed_body_sha256=_short_hash(headers.get("X-Body-SHA256")),
                **target,
                **_message_context(request_payload),
            )
        return a2a_request, parameters

    async def after_request(ctx: Any, a2a_response: Any, event: Any) -> Any:
        is_task_response = isinstance(a2a_response, tuple)
        response, update = a2a_response if is_task_response else (a2a_response, None)
        # The accumulated task can carry metadata from earlier stream updates.
        reply = update if update is not None else response
        metadata = _model_to_data(getattr(reply, "metadata", None)) or {}
        run = _RUNS.get(ctx.invocation_id)
        append_trace_events(metadata.get(TRACE_REPLY_KEY), run.state if run else None)
        # ADK calls this for every streamed event; act only on the final one.
        payload = _model_to_data(response)
        status = payload.get("status") if isinstance(payload, dict) else None
        task_state = _task_state(status.get("state") if isinstance(status, dict) else None)
        if task_state in _FINAL_TASK_STATES or (task_state is None and not is_task_response):
            if audit:
                await _audit(
                    owner,
                    "a2a.response.received",
                    direction="inbound",
                    wallet=_own_wallet(owner),
                    task_state=task_state,
                    task_id=payload.get("id") if isinstance(payload, dict) else None,
                    response_sha256=_short_hash(_safe_body_hash(payload)),
                    **target,
                )
        return event

    interceptor = RequestInterceptor(before_request=before_request, after_request=after_request)
    config = getattr(remote_agent, "_config", None)
    if config is None:
        return

    request_interceptors = [*(getattr(config, "request_interceptors", None) or [])]
    request_interceptors.append(interceptor)
    if hasattr(config, "model_copy"):
        remote_agent._config = config.model_copy(
            update={"request_interceptors": request_interceptors}
        )
    else:
        config.request_interceptors = request_interceptors


def _compose_agent_callbacks(
    weil_agent: Any,
    inner: Any,
    *,
    service: Optional[str],
    audit: bool,
    parent: Any = None,
) -> None:
    """Audit agent runs under *weil_agent*'s wallet and scope its secured tools.

    The caller (set by the inbound middleware) is authorized at the A2A
    boundary; inside the agent, @secured tools authorize as the agent itself.
    """
    tool_usage_by_call_id: dict[str, Any] = {}
    # Usage of model responses with no tool calls (e.g. the final answer),
    # keyed by run, recorded at adk.agent.after.
    usage_handles: dict[Any, list] = {}
    _compose_model_callbacks(inner, tool_usage_by_call_id, usage_handles)
    _compose_tool_callbacks(
        weil_agent,
        inner,
        audit=audit,
        parent=parent,
        tool_usage_by_call_id=tool_usage_by_call_id,
    )
    before = getattr(inner, "before_agent_callback", None)
    after = getattr(inner, "after_agent_callback", None)

    async def before_wrapper(*args: Any, **kwargs: Any) -> Any:
        ctx = _first_context(args, kwargs)
        usage_handles[_callback_run_key(ctx)] = []
        _warn_if_untraced(ctx)
        if audit:
            await _audit(
                weil_agent,
                "adk.agent.before",
                agent=getattr(inner, "name", ""),
                agent_type=type(inner).__name__,
                service=service,
                wallet=_own_wallet(weil_agent),
                # Set by the inbound middleware when this run serves an A2A call,
                # so a run can be traced back to the caller that triggered it.
                caller_wallet=_caller_wallet(weil_agent, parent),
            )
        return await _maybe_call(before, *args, **kwargs)

    async def after_wrapper(*args: Any, **kwargs: Any) -> Any:
        ctx = _first_context(args, kwargs)
        run_id = _callback_run_key(ctx)
        usages = usage_handles.pop(run_id, None) or []
        result = await _maybe_call(after, *args, **kwargs)
        if audit:
            await _audit(
                weil_agent,
                "adk.agent.after",
                agent=getattr(inner, "name", ""),
                agent_type=type(inner).__name__,
                service=service,
                wallet=_own_wallet(weil_agent),
                caller_wallet=_caller_wallet(weil_agent, parent),
                usage_metadata=[usage for usage, _ in usages] or None,
            )
            for _, token_usage in usages:
                await _record_token_usage(weil_agent, token_usage)
        return result

    _set_callback(inner, "before_agent_callback", before_wrapper)
    _set_callback(inner, "after_agent_callback", after_wrapper)


def _compose_tool_callbacks(
    weil_agent: Any,
    inner: Any,
    *,
    audit: bool,
    parent: Any = None,
    tool_usage_by_call_id: Optional[dict[str, Any]] = None,
) -> None:
    """Run @secured tools as *weil_agent* and audit every tool call.

    Every tool call is charged the token usage of the model response that
    requested it (once per response) and gets an audit record with its
    arguments and response. Tools guarded by ``@secured_user``/``@secured_admin``
    and agents exposed as tools (``AgentTool``, or ``mode='single_turn'``/
    ``'task'`` sub-agents that ADK wraps automatically) also carry their
    secured/agent metadata. Agent tools do not swap the wallet ContextVar: the
    sub-agent's own tools authorize as that sub-agent.

    A secured tool runs with the acting agent's wallet in the ContextVar. The
    token returned when it is set is kept until ADK's matching after-tool
    callback, which restores the previous context. The callbacks are paired by
    ADK's function-call ID.
    """
    if not hasattr(inner, "before_tool_callback"):
        return

    before = getattr(inner, "before_tool_callback", None)
    after = getattr(inner, "after_tool_callback", None)
    usage_by_call_id = tool_usage_by_call_id if tool_usage_by_call_id is not None else {}
    # Pair each before-tool context token with its after-tool callback.
    tokens: dict[Any, Any] = {}

    async def before_tool_wrapper(*args: Any, **kwargs: Any) -> Any:
        tool, tool_args, tool_context = _tool_callback_args(args, kwargs)
        secured = _secured_tool_info(tool)
        if audit:
            agent_info = _agent_tool_info(tool) if secured is None else None
            await _audit(
                weil_agent,
                "adk.tool.before",
                **_tool_context(
                    weil_agent, inner, tool, tool_context, secured or agent_info, parent
                ),
                args=tool_args,
            )
        if secured is not None:
            tokens[tool_context.function_call_id] = set_current_wallet_addr(
                _own_wallet(weil_agent),
                mode="adk",
                sentinel_host=weil_agent._sentinel_host,
                verify=weil_agent._verify,
            )
        return await _maybe_call(before, *args, **kwargs)

    async def after_tool_wrapper(*args: Any, **kwargs: Any) -> Any:
        tool, _, tool_context = _tool_callback_args(args, kwargs)
        try:
            result = await _maybe_call(after, *args, **kwargs)
            if audit:
                response = kwargs.get("tool_response", args[3] if len(args) > 3 else None)
                final_response = result if result is not None else response
                # Every tool call is charged the usage of the model response
                # that requested it and gets an audit record.
                usage_metadata, token_usage = _claim_model_usage(
                    usage_by_call_id, _tool_call_id(tool_context)
                )
                secured = _secured_tool_info(tool)
                agent_info = _agent_tool_info(tool) if secured is None else None
                await _audit(
                    weil_agent,
                    "adk.tool.after",
                    **_tool_context(
                        weil_agent, inner, tool, tool_context, secured or agent_info, parent
                    ),
                    # A user after-callback may replace the tool result; record
                    # what the model actually receives.
                    response=final_response,
                    usage_metadata=usage_metadata,
                )
                await _record_token_usage(weil_agent, token_usage)
            return result
        finally:
            if caller_tokens := tokens.pop(tool_context.function_call_id, None):
                reset_current_wallet_addr(caller_tokens)

    _set_callback(inner, "before_tool_callback", before_tool_wrapper)
    _set_callback(inner, "after_tool_callback", after_tool_wrapper)


def _compose_model_callbacks(
    inner: Any, usage_by_call_id: dict[str, Any], usage_handles: dict[Any, list]
) -> None:
    if not hasattr(inner, "after_model_callback"):
        return

    after = getattr(inner, "after_model_callback", None)

    async def after_model_wrapper(*args: Any, **kwargs: Any) -> Any:
        result = await _maybe_call(after, *args, **kwargs)
        llm_response = _model_callback_response(args, kwargs)
        final_response = result if result is not None else llm_response
        run_usages = usage_handles.get(_callback_run_key(_first_context(args, kwargs)))
        _remember_adk_model_usage(final_response, usage_by_call_id, run_usages)
        return result

    _set_callback(inner, "after_model_callback", after_model_wrapper)


def _model_callback_response(args: tuple, kwargs: dict) -> Any:
    if "llm_response" in kwargs:
        return kwargs["llm_response"]
    return args[1] if len(args) > 1 else None


def _remember_adk_model_usage(
    response: Any, usage_by_call_id: dict[str, Any], run_usages: Optional[list] = None
) -> None:
    """Map each function-call id in *response* to the response's usage.

    ``usage_metadata`` is the raw dump for the audit record; ``token_usage`` is
    ``(model, TokenUsage, timestamp)`` for agent_registry, or None if it has no
    tokens. The timestamp is taken here, when the model response arrives.
    All function calls of one response share one entry, so the response is
    charged once however many tools it calls (see ``_claim_model_usage``).
    A response with no function calls (e.g. the final answer) is appended to
    *run_usages* instead, to be recorded at adk.agent.after.
    """
    usage = adk_usage_metadata(response)
    if usage is None or not hasattr(response, "get_function_calls"):
        return
    token_usage = adk_token_usage(response)
    if token_usage is not None:
        token_usage = (*token_usage, _now_iso())
    function_calls = response.get_function_calls()
    if not function_calls:
        if run_usages is not None:
            run_usages.append((usage, token_usage))
        return
    entry = {"usage": usage, "token_usage": token_usage, "claimed": False}
    for function_call in function_calls:
        call_id = getattr(function_call, "id", None)
        if call_id:
            usage_by_call_id[str(call_id)] = entry


def _claim_model_usage(
    usage_by_call_id: dict[str, Any], call_id: Optional[str]
) -> tuple[Any, Any]:
    """``(usage_metadata, token_usage)`` of the model response that requested
    *call_id*, removing the call's entry. Returns ``(None, None)`` when there is
    none, or when another tool call from the same response already claimed it.
    """
    entry = usage_by_call_id.pop(call_id, None) if call_id else None
    if entry is None or entry["claimed"]:
        return None, None
    entry["claimed"] = True
    return entry["usage"], entry["token_usage"]


def _agent_tool_info(tool: Any) -> Optional[dict[str, Any]]:
    """Audit fields for an agent exposed as a tool, or None for other tools.

    Covers ``AgentTool`` and its subclasses, including the
    ``_SingleTurnAgentTool``/``_TaskAgentTool`` ADK adds for sub-agents with
    ``mode='single_turn'``/``'task'``. Matched by class name so this works
    without importing ADK and across ADK versions.
    """
    agent = getattr(tool, "agent", None)
    if agent is None or not any(cls.__name__ == "AgentTool" for cls in type(tool).__mro__):
        return None
    proxy = getattr(agent, "__weil_agent__", None)
    return {
        "tool_kind": "agent",
        "sub_agent": getattr(agent, "name", None) or None,
        "sub_agent_mode": str(getattr(agent, "mode", None) or "") or None,
        "sub_agent_wallet": (
            _own_wallet(proxy) if proxy is not None and _has_own_identity(proxy) else None
        ),
    }


def _tool_callback_args(args: tuple, kwargs: dict) -> tuple[Any, Any, Any]:
    """(tool, args, tool_context) from an ADK tool callback, positional or keyword."""
    positional = list(args) + [None] * 3
    return (
        kwargs.get("tool", positional[0]),
        kwargs.get("args", positional[1]),
        kwargs.get("tool_context", positional[2]),
    )


def _tool_call_id(tool_context: Any) -> Optional[str]:
    for attr in ("function_call_id", "tool_call_id", "call_id", "id"):
        value = getattr(tool_context, attr, None)
        if value:
            return str(value)
    return None


_untraced_warned = False


def _warn_if_untraced(ctx: Any) -> None:
    """Warn once when a run has no WeilTracePlugin, since it then records no trace."""
    global _untraced_warned
    if _untraced_warned:
        return
    manager = getattr(getattr(ctx, "_invocation_context", None), "plugin_manager", None)
    if manager is not None and manager.get_plugin(_TRACE_PLUGIN) is None:
        _untraced_warned = True
        log.warning(
            "weil_ai: this ADK run is not traced. Run it with weil_agent.app() "
            "(or to_secure_a2a) so the Weil trace plugin is attached."
        )


async def _add_trace_reply(ctx: Any, final_event: Any) -> Any:
    if callee_events := joined_trace_events():
        if final_event.metadata is None:
            final_event.metadata = {}
        # Snapshot the callee's events so later changes to the trace stay local.
        final_event.metadata.update({TRACE_REPLY_KEY: callee_events.copy()})
    return final_event

def _tool_context(
    weil: Any,
    inner: Any,
    tool: Any,
    tool_context: Any,
    secured: Optional[dict[str, str]] = None,
    parent: Any = None,
) -> dict[str, Any]:
    return {
        "agent": getattr(inner, "name", None) or None,
        "tool": getattr(tool, "name", None),
        "tool_call_id": _tool_call_id(tool_context),
        **(secured or {}),
        "wallet": _own_wallet(weil),
        "caller_wallet": _caller_wallet(weil, parent),
    }


def _add_request_headers(parameters: Any, headers: dict[str, str]) -> None:
    if getattr(parameters, "client_call_context", None) is None:
        try:
            # a2a-sdk >= 1.0
            from a2a.client import ClientCallContext
        except ImportError:
            try:
                # a2a-sdk < 1.0
                from a2a.client.middleware import ClientCallContext
            except ImportError as exc:
                # Never fall through silently: without a call context the
                # signed auth headers are dropped and the request goes out
                # unauthenticated.
                raise RuntimeError(
                    "weil_ai: cannot import ClientCallContext from a2a-sdk; "
                    "refusing to send an unsigned A2A request"
                ) from exc
        parameters.client_call_context = ClientCallContext()

    client_call_context = parameters.client_call_context
    if hasattr(client_call_context, "service_parameters"):
        service_parameters = getattr(client_call_context, "service_parameters", None)
        client_call_context.service_parameters = {
            **(service_parameters or {}),
            **headers,
        }
        return

    state = dict(getattr(client_call_context, "state", None) or {})
    http_kwargs = dict(state.get("http_kwargs") or {})
    http_kwargs["headers"] = {**(http_kwargs.get("headers") or {}), **headers}
    state["http_kwargs"] = http_kwargs
    client_call_context.state = state


async def _record_token_usage(weil: Any, token_usage: Any) -> None:
    """Send ``(model, TokenUsage, timestamp)`` to ``agent_registry::weil`` on
    the agent's home pod. A no-op when *token_usage* is None; failures are
    swallowed so usage tracking never breaks an agent run."""
    if token_usage is None:
        return
    try:
        model, usage, timestamp = token_usage
        result = weil._record_token_usage_async(model, usage, timestamp)
        if inspect.isawaitable(result):
            await result
    except Exception:
        return


# ----------------------------------------------------------------------
# Audit context builders
#
# Everything below extracts *metadata* -- addresses, service names, ids,
# sizes, hashes, outcomes. Message parts, header signatures and the signed
# X-Message payload are deliberately left out: audit records are immutable
# and public to anyone who can read the auditor applet. The one exception is
# @secured tool calls (_compose_tool_callbacks), whose arguments and response
# are recorded by design.
# ----------------------------------------------------------------------


def _elapsed_ms(started: float) -> int:
    return int((time.monotonic() - started) * 1000)


def _serving_agent_context(weil: Any) -> dict[str, Any]:
    inner = _inner(weil)
    return {
        "agent": getattr(inner, "name", None) or None,
        "agent_wallet": _own_wallet(weil),
    }


def _request_context(scope: dict, body: bytes, signed_payload: Any) -> dict[str, Any]:
    """HTTP + JSON-RPC envelope facts for an inbound A2A request."""
    client = scope.get("client") or ()
    headers = _headers_from_scope(scope)
    context: dict[str, Any] = {
        "path": scope.get("path") or None,
        "peer": client[0] if client else None,
        "user_agent": headers.get("user-agent") or None,
        "body_bytes": len(body) or None,
        "body_sha256": _short_hash(_safe_body_hash(signed_payload)),
    }
    try:
        envelope = json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        envelope = None
    if isinstance(envelope, dict):
        context["rpc_method"] = envelope.get("method") or None
        context["rpc_id"] = envelope.get("id") or None
    context.update(_message_context(signed_payload))
    return context


def _message_context(payload: Any) -> dict[str, Any]:
    """Correlation ids from an A2A message (camelCase or snake_case)."""
    if not isinstance(payload, dict):
        return {}
    return {
        "message_id": payload.get("messageId") or payload.get("message_id"),
        "task_id": payload.get("taskId") or payload.get("task_id"),
        "context_id": payload.get("contextId") or payload.get("context_id"),
    }


# Terminal task states: no further events are expected. input_required and
# auth_required only pause the task (it resumes on a follow-up), so they are not here.
_FINAL_TASK_STATES = {
    "completed",
    "failed",
    "canceled",
    "cancelled",
    "rejected",
}


def _task_state(state: Any) -> Optional[str]:
    """Normalise an A2A task state ("completed", "TASK_STATE_COMPLETED", ...)."""
    if not state:
        return None
    return str(state).lower().removeprefix("task_state_")


def _remote_target_context(remote_agent: Any) -> dict[str, Any]:
    config = getattr(remote_agent, "_config", None)
    agent_card = getattr(config, "agent_card", None)
    url = getattr(config, "url", None) or getattr(agent_card, "url", None)
    if url is None and isinstance(agent_card, str):
        url = agent_card
    return {
        "target": getattr(remote_agent, "name", None) or None,
        "target_url": url,
    }


def _first_context(args: tuple, kwargs: dict) -> Any:
    """The ADK CallbackContext, wherever the framework chose to pass it."""
    if args:
        return args[0]
    for key in ("callback_context", "context", "ctx"):
        if key in kwargs:
            return kwargs[key]
    return None


def _callback_run_key(ctx: Any) -> Any:
    return _invocation_context(ctx).get("invocation_id") or (
        id(ctx) if ctx is not None else None
    )


def _invocation_context(ctx: Any) -> dict[str, Any]:
    """ADK run correlation ids, best effort across ADK versions."""
    if ctx is None:
        return {}
    invocation = getattr(ctx, "_invocation_context", None)
    session = getattr(invocation, "session", None) or getattr(ctx, "session", None)
    return {
        "invocation_id": getattr(ctx, "invocation_id", None)
        or getattr(invocation, "invocation_id", None),
        "session_id": getattr(session, "id", None),
        "app_name": getattr(session, "app_name", None)
        or getattr(invocation, "app_name", None),
        "user_id": getattr(session, "user_id", None)
        or getattr(invocation, "user_id", None),
    }


def _verify_failure_context(headers: dict[str, str], signed_payload: Any) -> dict[str, Any]:
    """Why verification failed, so a 401 is actionable without a repro.

    Distinguishes the three failures that look identical from the outside:
    headers never sent, a stale/replayed timestamp, and a body that does not
    match the one that was signed. Anything else is a signature mismatch.
    """
    missing = [name for name in _REQUIRED_AUTH_HEADERS if not headers.get(name)]
    if missing:
        return {"reason": "missing_auth_headers", "missing_headers": missing}

    try:
        skew = int(time.time()) - int(headers["x-timestamp"])
    except (TypeError, ValueError):
        return {"reason": "malformed_timestamp", "timestamp": headers.get("x-timestamp")}
    if abs(skew) > MAX_TIMESTAMP_AGE_SECONDS:
        return {
            "reason": "stale_timestamp",
            "timestamp_skew_s": skew,
            "max_age_s": MAX_TIMESTAMP_AGE_SECONDS,
        }

    try:
        signed = json.loads(headers["x-message"])
    except (TypeError, ValueError):
        return {"reason": "malformed_signed_message"}
    if not isinstance(signed, dict):
        return {"reason": "malformed_signed_message"}

    signed_hash = signed.get("body_sha256")
    actual_hash = _safe_body_hash(signed_payload)
    if signed_hash and actual_hash and signed_hash != actual_hash:
        return {
            "reason": "body_hash_mismatch",
            "signed_body_sha256": _short_hash(signed_hash),
            "actual_body_sha256": _short_hash(actual_hash),
        }
    if not signed_hash:
        return {"reason": "unbound_body", "detail": "signed message omits body_sha256"}

    return {"reason": "signature_mismatch"}


def _safe_body_hash(payload: Any) -> Optional[str]:
    try:
        return _body_sha256(payload)
    except Exception:
        return None


async def _maybe_call(fn: Any, *args: Any, **kwargs: Any) -> Any:
    if fn is None:
        return None
    if isinstance(fn, list):
        result = None
        for callback in fn:
            result = await _maybe_call(callback, *args, **kwargs)
            if result is not None:
                return result
        return result
    result = fn(*args, **kwargs)
    if inspect.isawaitable(result):
        return await result
    return result


def _set_callback(obj: Any, name: str, value: Any) -> None:
    try:
        setattr(obj, name, value)
    except Exception:
        if hasattr(obj, "model_copy"):
            updated = obj.model_copy(update={name: value})
            obj.__dict__.update(updated.__dict__)


def _sub_agents(agent: Any) -> list[Any]:
    """Agents *agent* delegates to: its sub_agents plus any wrapped as AgentTool."""
    agents = list(getattr(agent, "sub_agents", None) or [])
    for tool in getattr(agent, "tools", None) or []:
        if type(tool).__name__ == "AgentTool" and getattr(tool, "agent", None) is not None:
            agents.append(tool.agent)
    return agents


def _secure_config(agent: Any) -> dict[str, Any]:
    return getattr(agent, _SECURE_A2A_ATTR, {}) or {}


def _looks_like_remote_a2a_agent(agent: Any) -> bool:
    cls_name = agent.__class__.__name__.lower()
    return "remote" in cls_name and "a2a" in cls_name


def _model_to_data(value: Any) -> Any:
    if hasattr(value, "model_dump"):
        return value.model_dump(mode="json", by_alias=True, exclude_none=True)
    if hasattr(value, "dict"):
        return value.dict(by_alias=True, exclude_none=True)
    if hasattr(value, "DESCRIPTOR"):
        # protobuf message (a2a-sdk >= 1.0 uses protobuf, not pydantic).
        # Must mirror the wire encoding exactly -- a2a's JSONRPC transport
        # serialises with MessageToDict() defaults (camelCase) -- or the
        # signed body hash will not match what the server receives.
        from google.protobuf.json_format import MessageToDict

        return MessageToDict(value)
    return value


def _signed_payload_from_http_body(body: bytes) -> Any:
    try:
        parsed = json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        return body
    if not isinstance(parsed, dict):
        return parsed

    params = parsed.get("params")
    if isinstance(params, dict):
        for key in ("message", "request"):
            value = params.get(key)
            if isinstance(value, dict):
                return value
        return params

    for key in ("message", "request"):
        value = parsed.get(key)
        if isinstance(value, dict):
            return value
    return parsed


async def _read_body(receive: Any) -> bytes:
    chunks = []
    more_body = True
    while more_body:
        message = await receive()
        chunks.append(message.get("body", b""))
        more_body = message.get("more_body", False)
    return b"".join(chunks)


def _replay_body(body: bytes) -> Any:
    """Re-feed an already-drained request body to the downstream ASGI app.

    The middleware consumes the original receive() stream to hash the body, so
    the app needs the bytes handed back. After that single replay there are no
    further client messages: returning another http.request immediately would
    busy-loop any app that polls receive() to watch for a disconnect -- which
    is exactly what the A2A server does while streaming an SSE response. So
    later calls block instead, and are cancelled when the request is torn down.
    """
    sent = False

    async def receive() -> dict:
        nonlocal sent
        if sent:
            await asyncio.Event().wait()  # never set; cancelled on teardown
        sent = True
        return {"type": "http.request", "body": body, "more_body": False}

    return receive


def _headers_from_scope(scope: dict) -> dict[str, str]:
    return {
        key.decode("latin1").lower(): value.decode("latin1")
        for key, value in scope.get("headers", [])
    }


async def _send_plain(send: Any, status: int, body: Any) -> None:
    if isinstance(body, str):
        body = body.encode("utf-8")
    await send(
        {
            "type": "http.response.start",
            "status": status,
            "headers": [(b"content-type", b"text/plain; charset=utf-8")],
        }
    )
    await send({"type": "http.response.body", "body": body})
