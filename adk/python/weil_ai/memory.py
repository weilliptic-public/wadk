"""Framework tool adapters for the Pensieve graph-memory applet.

The twelve tools come from :mod:`weil_ai.pensieve_tools`, which holds them as
the applet declares them: each one's name, description and parameters are
those of the Pensieve applet's method of the same name, without ``agent_id``. A call goes to that method with the model's arguments as
they are, through :meth:`weil_wallet.pensieve.Pensieve.invoke`, which adds the
agent's own wallet as ``agent_id``; so the model cannot reach another agent's
memory, and nothing between the model and the applet drops an argument.
Building the tools makes no network call.

When the applet changes a method, change its definition in
:mod:`weil_ai.pensieve_tools` to match. An
optional parameter the definition lacks only goes unused; a required one it
lacks makes that tool's calls fail with the applet's error, which the model is
shown.
"""

from __future__ import annotations

import json
from typing import Any, Callable, Mapping, Optional

from weil_wallet.pensieve import Pensieve
from weil_wallet.transaction import TransactionResult

from .pensieve_tools import MemoryToolSpec, memory_tool_specs

PENSIEVE_TOOL_NAMES = frozenset(
    {
        "remember_entity",
        "remember_relation",
        "remember_batch",
        "add_observations",
        "forget_observations",
        "forget_entities",
        "forget_relation",
        "recall_entity",
        "search_memory",
        "traverse",
        "list_relation_types",
        "recall_graph",
    }
)

def coerce(value: Any, schema: Any) -> Any:
    """Bring a model's argument to the shape *schema* declares, where a model
    commonly gets it slightly wrong: an object or list sent as JSON text, a
    single item where a list is declared, a number sent as text. Anything else
    is passed on untouched for the applet to judge."""

    if value is None or not isinstance(schema, Mapping):
        return value
    kind = schema.get("type")
    if kind == "object":
        if isinstance(value, str) and value.strip().startswith("{"):
            value = _parse(value, value)
        props = schema.get("properties")
        if isinstance(value, Mapping) and isinstance(props, Mapping):
            return {k: coerce(v, props.get(k)) for k, v in value.items()}
        return value
    if kind == "array":
        if isinstance(value, str) and value.strip().startswith("["):
            value = _parse(value, value)
        items = list(value) if isinstance(value, (list, tuple)) else [value]
        return [coerce(item, schema.get("items")) for item in items if item is not None]
    if kind == "integer":
        if isinstance(value, bool):
            return value
        if isinstance(value, (int, float)):
            return int(value)
        try:
            return int(str(value).strip())
        except ValueError:
            return value
    if kind == "string" and not isinstance(value, str):
        return value if isinstance(value, (dict, list)) else str(value)
    return value


def _parse(text: str, default: Any) -> Any:
    try:
        return json.loads(text)
    except ValueError:
        return default


class _MemoryCaller:
    """Calls the applet for *owner*'s tools, and resolves where the list comes from."""

    def __init__(self, owner: Any) -> None:
        self.owner = owner
        self.pensieve = Pensieve(owner)

    async def call(self, spec: MemoryToolSpec, args: Optional[Mapping[str, Any]]) -> Any:
        """The applet's answer, or ``{"error": ...}`` for the model to read and correct."""

        props = (spec.parameters or {}).get("properties") or {}
        sent = {k: coerce(v, props.get(k)) for k, v in (args or {}).items() if k != "agent_id"}
        try:
            return _unwrap_result(
                await self.pensieve.invoke(_agent_id(self.owner), spec.name, sent)
            )
        except Exception as exc:  # returned, not raised, so the model can explain or retry
            return {"error": f"{spec.name} failed: {exc}"}


def make_langchain_pensieve_tools(owner: Any) -> list[Any]:
    """Return LangChain tools bound to *owner*'s wallet-scoped Pensieve memory."""

    try:
        from langchain_core.tools import StructuredTool
    except ImportError as exc:
        raise ImportError(
            "langchain-core is required for LangChain Pensieve tools"
        ) from exc

    caller = _MemoryCaller(owner)
    tools = []
    for spec in memory_tool_specs():

        async def arun(_spec: MemoryToolSpec = spec, **kwargs: Any) -> Any:
            return await caller.call(_spec, kwargs)

        def run(_spec: MemoryToolSpec = spec, **kwargs: Any) -> Any:
            return _run_sync(caller.call(_spec, kwargs))

        tools.append(
            StructuredTool(
                name=spec.name,
                description=spec.description,
                args_schema=spec.parameters,
                func=run,
                coroutine=arun,
            )
        )
    return tools


def make_adk_pensieve_tools(owner: Any) -> list[Any]:
    """Return Google ADK tools bound to *owner*'s wallet-scoped Pensieve memory."""

    caller = _MemoryCaller(owner)
    specs = memory_tool_specs()
    try:
        from google.adk.tools import BaseTool
        from google.genai import types
    except ImportError:
        return [_plain_function(caller, spec) for spec in specs]

    class PensieveTool(BaseTool):
        """One memory method, declared as the applet declares it."""

        def __init__(self, spec: MemoryToolSpec) -> None:
            super().__init__(name=spec.name, description=spec.description)
            self._spec = spec

        def _get_declaration(self) -> types.FunctionDeclaration:
            return types.FunctionDeclaration(
                name=self._spec.name,
                description=self._spec.description,
                parameters_json_schema=self._spec.parameters,
            )

        async def run_async(self, *, args: dict[str, Any], tool_context: Any) -> Any:
            result = await caller.call(self._spec, args)
            return result if isinstance(result, dict) else {"result": result}

    return [PensieveTool(spec) for spec in specs]


def make_strands_pensieve_tools(owner: Any) -> list[Any]:
    """Return Strands tools bound to *owner*'s wallet-scoped Pensieve memory."""

    try:
        from strands.tools import PythonAgentTool
    except ImportError as exc:
        raise ImportError(
            "strands-agents is required for Strands Pensieve tools"
        ) from exc

    caller = _MemoryCaller(owner)
    tools = []
    for spec in memory_tool_specs():

        async def run(tool_use: Any, _spec: MemoryToolSpec = spec, **_state: Any) -> Any:
            result = await caller.call(_spec, tool_use.get("input") or {})
            failed = isinstance(result, dict) and set(result) == {"error"}
            return {
                "toolUseId": tool_use.get("toolUseId"),
                "status": "error" if failed else "success",
                "content": [{"text": json.dumps(result, default=str)}],
            }

        run.__name__ = spec.name
        tools.append(
            PythonAgentTool(
                spec.name,
                {
                    "name": spec.name,
                    "description": spec.description,
                    "inputSchema": {"json": spec.parameters},
                },
                run,
            )
        )
    return tools


def append_unique_tools(existing: Any, additions: list[Any]) -> list[Any]:
    """Append tools by name without duplicating caller-provided tools."""

    tools = list(existing or [])
    names = {_tool_name(tool) for tool in tools}
    for tool in additions:
        name = _tool_name(tool)
        if name not in names:
            tools.append(tool)
            names.add(name)
    return tools


def _plain_function(caller: _MemoryCaller, spec: MemoryToolSpec) -> Callable[..., Any]:
    """An async function for one tool, when no framework is installed."""

    async def run(**kwargs: Any) -> Any:
        return await caller.call(spec, kwargs)

    run.__name__ = spec.name
    run.__qualname__ = spec.name
    run.__doc__ = spec.description
    return run


def _agent_id(owner: Any) -> str:
    return _client(owner).wallet_addr()


def _client(owner: Any) -> Any:
    get_client = getattr(owner, "_get_client", None)
    if callable(get_client):
        return get_client()
    return owner


def _unwrap_result(result: Any) -> Any:
    if not isinstance(result, TransactionResult):
        return result
    if not result.txn_result:
        return result
    try:
        envelope = json.loads(result.txn_result)
    except ValueError:
        return result.txn_result
    if isinstance(envelope, dict):
        if "Err" in envelope:
            raise RuntimeError(str(envelope["Err"]))
        if "Ok" in envelope:
            return _maybe_parse_json(envelope["Ok"])
    return envelope


def _maybe_parse_json(value: Any) -> Any:
    if not isinstance(value, str):
        return value
    try:
        return json.loads(value)
    except ValueError:
        return value


def _run_sync(coro: Any) -> Any:
    from .mcp import _run_sync as run_sync

    return run_sync(coro)


def _tool_name(tool: Any) -> str:
    return str(
        getattr(tool, "name", None)
        or getattr(tool, "tool_name", None)
        or getattr(tool, "__name__", None)
        or getattr(getattr(tool, "func", None), "__name__", None)
        or ""
    )
