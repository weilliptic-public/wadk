"""Framework tool adapters for the Pensieve graph-memory applet."""

from __future__ import annotations

import copy
import json
import sys
import threading
from typing import Any, Callable, Mapping, Optional

from weil_wallet.pensieve import MUTATE_METHODS, Pensieve
from weil_wallet.transaction import TransactionResult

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


class MemoryToolSpec:
    """One Pensieve tool: name, description, and argument schema."""

    __slots__ = ("name", "description", "parameters")

    def __init__(self, name: str, description: str, parameters: dict[str, Any]) -> None:
        self.name = name
        self.description = description
        self.parameters = parameters


def memory_tool_specs(tool_list: Any) -> list[MemoryToolSpec]:
    """Parse an applet tool listing into :class:`MemoryToolSpec` objects.

    Args:
        tool_list: Decoded list of tool entries, or its JSON string form.
    """
    if isinstance(tool_list, str):
        tool_list = json.loads(tool_list)
    if not isinstance(tool_list, list):
        raise ValueError(f"memory tool list is not a list: {tool_list!r}")
    specs = []
    for entry in tool_list:
        function = entry.get("function", entry) if isinstance(entry, Mapping) else {}
        name = str(function.get("name") or "")
        if name:
            specs.append(
                MemoryToolSpec(
                    name,
                    str(function.get("description") or "").strip(),
                    _without_agent_id(function.get("parameters")),
                )
            )
    return specs


def _without_agent_id(parameters: Any) -> dict[str, Any]:
    """Copy the schema without ``agent_id`` and supply missing array item types."""
    params = dict(copy.deepcopy(parameters)) if isinstance(parameters, Mapping) else {}
    if not params:
        params = {"type": "object", "properties": {}}
    props = params.get("properties")
    if isinstance(props, dict):
        props.pop("agent_id", None)
    required = params.get("required")
    if isinstance(required, list):
        params["required"] = [r for r in required if r != "agent_id"]
    _type_untyped_items(params)
    return params


def _type_untyped_items(schema: Any) -> None:
    """Give untyped arrays a string item type, recursively."""
    if not isinstance(schema, dict):
        return
    if schema.get("type") == "array" and not isinstance(schema.get("items"), dict):
        schema["items"] = {"type": "string"}
    for child in (schema.get("properties") or {}).values():
        _type_untyped_items(child)
    _type_untyped_items(schema.get("items"))


def coerce(value: Any, schema: Any) -> Any:
    """Coerce a model-supplied value to the type in its schema."""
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
    if kind == "string" and not isinstance(value, (str, dict, list)):
        return str(value)
    return value


def _parse(value: Any, default: Any) -> Any:
    """Decode JSON, returning *default* if decoding fails."""
    try:
        return json.loads(value)
    except (TypeError, ValueError):
        return default


STARTUP_WAIT_SECONDS = 5.0


class _Memory:
    """Pensieve wrapper shared by the framework adapters."""

    def __init__(self, owner: Any) -> None:
        self.owner = owner
        self.pensieve = Pensieve(owner)
        self._specs: Optional[list[MemoryToolSpec]] = None

    async def specs(self) -> list[MemoryToolSpec]:
        """Return the applet's tool specs, cached after the first success."""
        if self._specs is not None:
            return self._specs
        try:
            listed = _unwrap_result(await self.pensieve.tools())
            self._specs = memory_tool_specs(listed)
        except Exception as exc:
            print(f"[weil] memory tools unavailable for now: {exc}", file=sys.stderr)
            return []
        return self._specs

    def prefetch(self, wait: float = STARTUP_WAIT_SECONDS) -> list[MemoryToolSpec]:
        """Warm the specs cache in the background for up to *wait* seconds."""
        thread = threading.Thread(target=lambda: _run_sync(self.specs()), daemon=True)
        thread.start()
        thread.join(wait)
        if self._specs is None:
            print("[weil] memory tools not loaded at startup; retrying on first use", file=sys.stderr)
            return []
        return self._specs

    async def call(self, spec: MemoryToolSpec, args: Optional[Mapping[str, Any]]) -> Any:
        """Invoke the applet method, ignoring any model-supplied ``agent_id``."""
        props = (spec.parameters or {}).get("properties") or {}
        sent = {k: coerce(v, props.get(k)) for k, v in (args or {}).items() if k != "agent_id"}
        try:
            result = await self.pensieve.invoke(_agent_id(self.owner), spec.name, sent)
            if spec.name in MUTATE_METHODS:
                # Submitted without waiting, so there is no applet result yet.
                return {"status": "submitted"}
            return _unwrap_result(result)
        except Exception as exc:
            return {"error": f"{spec.name} failed: {exc}"}


def make_langchain_pensieve_tools(owner: Any) -> list[Any]:
    """Create LangChain tools bound to *owner*'s wallet-scoped Pensieve memory."""

    try:
        from langchain_core.tools import StructuredTool
    except ImportError as exc:
        raise ImportError(
            "langchain-core is required for LangChain Pensieve tools"
        ) from exc

    memory = _Memory(owner)
    tools = []
    for spec in memory.prefetch():

        def run(_spec: MemoryToolSpec = spec, **kwargs: Any) -> Any:
            return _run_sync(memory.call(_spec, kwargs))

        tools.append(
            StructuredTool(
                name=spec.name,
                description=spec.description,
                args_schema=spec.parameters,
                func=run,
                coroutine=_make_async_tool(memory, spec),
            )
        )
    return tools


def make_adk_pensieve_tools(owner: Any) -> list[Any]:
    """Create Google ADK tools bound to *owner*'s wallet-scoped Pensieve memory."""

    memory = _Memory(owner)
    try:
        from google.adk.tools import BaseTool
        from google.adk.tools.base_toolset import BaseToolset
        from google.genai import types
    except ImportError:
        return [_make_async_tool(memory, spec) for spec in memory.prefetch()]

    class PensieveTool(BaseTool):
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
            result = await memory.call(self._spec, args)
            return result if isinstance(result, dict) else {"result": result}

    class PensieveToolset(BaseToolset):
        """ADK toolset that materializes tools on first use."""

        def __init__(self) -> None:
            super().__init__()
            self.name = "weil_memory"
            self._tools: Optional[list[BaseTool]] = None

        async def get_tools(self, readonly_context: Any = None) -> list[BaseTool]:
            if self._tools is None:
                specs = await memory.specs()
                if not specs:
                    return []
                self._tools = [PensieveTool(spec) for spec in specs]
            return self._tools

        async def close(self) -> None:
            return None

    memory.prefetch()
    return [PensieveToolset()]


def make_strands_pensieve_tools(owner: Any) -> list[Any]:
    """Create Strands tools bound to *owner*'s wallet-scoped Pensieve memory."""

    try:
        from strands.tools import PythonAgentTool
    except ImportError as exc:
        raise ImportError(
            "strands-agents is required for Strands Pensieve tools"
        ) from exc

    memory = _Memory(owner)
    tools = []
    for spec in memory.prefetch():

        async def run(tool_use: Any, _spec: MemoryToolSpec = spec, **_state: Any) -> Any:
            result = await memory.call(_spec, tool_use.get("input") or {})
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
    """Append tools by name, skipping any duplicates."""

    tools = list(existing or [])
    names = {_tool_name(tool) for tool in tools}
    for tool in additions:
        name = _tool_name(tool)
        if name not in names:
            tools.append(tool)
            names.add(name)
    return tools


def _make_async_tool(memory: _Memory, spec: MemoryToolSpec) -> Callable[..., Any]:
    """Create an async callable for *spec*."""

    async def run(**kwargs: Any) -> Any:
        return await memory.call(spec, kwargs)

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
            return _parse(envelope["Ok"], envelope["Ok"])
    return envelope


def _run_sync(coro: Any) -> Any:
    from .mcp import _run_sync as run_sync

    return run_sync(coro)


def _tool_name(tool: Any) -> str:
    """Get a tool's name across supported framework conventions."""
    return str(
        getattr(tool, "name", None)
        or getattr(tool, "tool_name", None)
        or getattr(tool, "__name__", None)
        or getattr(getattr(tool, "func", None), "__name__", None)
        or ""
    )
