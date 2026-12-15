"""Pensieve graph-memory applet helpers for Weil agents."""

from __future__ import annotations

import asyncio
import json
from typing import Any, Mapping, Optional, Union

from .client import WeilClient, _BridgeLocal, _on_bridge
from .constants import PENSIEVE_APPLET_SVC_NAME
from .contract import ContractId
from .transaction import TransactionResult


# Methods that change memory. They are submitted without waiting for the chain,
# so a failure after submission is not reported back.
MUTATE_METHODS = frozenset(
    {
        "remember_entity",
        "remember_relation",
        "remember_batch",
        "add_observations",
        "forget_observations",
        "forget_entities",
        "forget_relation",
    }
)


class Pensieve:
    """Client for the Pensieve graph-memory applet.

    The wrapper accepts either a :class:`weil_wallet.WeilClient` or a
    :class:`weil_ai.WeilAgent`-like object with ``_get_client()``. Calls are
    submitted through the same transaction path used by ``WeilClient.audit``.
    """

    def __init__(
        self,
        owner: Any,
        *,
        svc_name: str = PENSIEVE_APPLET_SVC_NAME,
        contract_id: Optional[Union[str, ContractId]] = None,
    ) -> None:
        self._client = _coerce_client(owner)
        self._svc_name = svc_name
        self._contract_id_explicit = contract_id is not None
        self._contract_id = (
            ContractId(contract_id) if isinstance(contract_id, str) else contract_id
        )
        self._contract_wallet_addr: Optional[str] = None
        # Pensieve tools may run on several event loops; the lookup, and the
        # lock guarding it, run on the client's bridge loop.
        self._contract_id_lock: _BridgeLocal[asyncio.Lock] = _BridgeLocal(asyncio.Lock)

    async def _get_contract_id(self) -> ContractId:
        async def on_bridge() -> ContractId:
            async with self._contract_id_lock.get():
                if self._contract_id_explicit and self._contract_id is not None:
                    return self._contract_id
                wallet_addr = self._client.wallet_addr()
                if (
                    self._contract_id is not None
                    and self._contract_wallet_addr == wallet_addr
                ):
                    return self._contract_id
                self._contract_id = await WeilClient.get_applet_id_for_name(
                    self._client._http_client,
                    self._svc_name,
                    wallet_address=wallet_addr,
                )
                self._contract_wallet_addr = wallet_addr
                return self._contract_id

        return await _on_bridge(on_bridge())

    async def _execute(
        self,
        method_name: str,
        method_args: Mapping[str, Any],
    ) -> TransactionResult:
        contract_id = await self._get_contract_id()
        return await self._client.to_contract_client(contract_id).execute(
            method_name,
            json.dumps(method_args),
            should_hide_args=False,
            is_non_blocking=method_name in MUTATE_METHODS,
        )

    async def remember_entity(
        self,
        agent_id: str,
        name: str,
        entity_type: str,
        observations: list[str],
    ) -> TransactionResult:
        """Create or update an entity with typed observations."""
        return await self._execute(
            "remember_entity",
            {
                "agent_id": agent_id,
                "name": name,
                "entity_type": entity_type,
                "observations": observations,
            },
        )

    async def remember_relation(
        self,
        agent_id: str,
        source: str,
        source_type: str,
        relation: str,
        target: str,
        target_type: str,
    ) -> TransactionResult:
        """Create or update a directed relation between two entities."""
        return await self._execute(
            "remember_relation",
            {
                "agent_id": agent_id,
                "source": source,
                "source_type": source_type,
                "relation": relation,
                "target": target,
                "target_type": target_type,
            },
        )

    async def remember_batch(
        self,
        agent_id: str,
        graph_json: Union[str, Mapping[str, Any]],
    ) -> TransactionResult:
        """Store a graph-memory batch from JSON text or a mapping."""
        if isinstance(graph_json, str):
            graph_json = json.loads(graph_json)
        return await self._execute(
            "remember_batch",
            {"agent_id": agent_id, "graph_json": graph_json},
        )

    async def add_observations(
        self,
        agent_id: str,
        entity: str,
        entity_type: str,
        observations: list[str],
    ) -> TransactionResult:
        """Append observations to an existing entity."""
        return await self._execute(
            "add_observations",
            {
                "agent_id": agent_id,
                "entity": entity,
                "entity_type": entity_type,
                "observations": observations,
            },
        )

    async def forget_observations(
        self,
        agent_id: str,
        entity: str,
        entity_type: str,
        observations: list[str],
    ) -> TransactionResult:
        """Remove selected observations from an entity."""
        return await self._execute(
            "forget_observations",
            {
                "agent_id": agent_id,
                "entity": entity,
                "entity_type": entity_type,
                "observations": observations,
            },
        )

    async def forget_entities(
        self,
        agent_id: str,
        entities: list[Mapping[str, str]],
    ) -> TransactionResult:
        """Delete entities by name and type."""
        return await self._execute(
            "forget_entities",
            {
                "agent_id": agent_id,
                "entities": [
                    {"name": e["name"], "entity_type": e["entity_type"]} for e in entities
                ],
            },
        )

    async def forget_relation(
        self,
        agent_id: str,
        source: str,
        source_type: str,
        relation: str,
        target: str,
        target_type: str,
    ) -> TransactionResult:
        """Delete a directed relation between two entities."""
        return await self._execute(
            "forget_relation",
            {
                "agent_id": agent_id,
                "source": source,
                "source_type": source_type,
                "relation": relation,
                "target": target,
                "target_type": target_type,
            },
        )

    async def recall_entity(
        self,
        agent_id: str,
        name: str,
        entity_type: str,
    ) -> TransactionResult:
        """Fetch a stored entity by name and type."""
        return await self._execute(
            "recall_entity",
            {"agent_id": agent_id, "name": name, "entity_type": entity_type},
        )

    async def search_memory(
        self,
        agent_id: str,
        text: str,
        limit: Optional[int] = None,
    ) -> TransactionResult:
        """Search graph memory by text, optionally limiting result count."""
        return await self._execute(
            "search_memory",
            {"agent_id": agent_id, "text": text, "limit": limit},
        )

    async def traverse(
        self,
        agent_id: str,
        start: str,
        start_type: str,
        relation: Optional[str] = None,
        direction: Optional[str] = None,
        depth: Optional[int] = None,
    ) -> TransactionResult:
        """Traverse memory graph edges from a starting entity."""
        return await self._execute(
            "traverse",
            {
                "agent_id": agent_id,
                "start": start,
                "start_type": start_type,
                "relation": relation,
                "direction": direction,
                "depth": depth,
            },
        )

    async def list_relation_types(
        self,
        agent_id: str,
        name: str,
        entity_type: str,
    ) -> TransactionResult:
        """List relation types attached to an entity."""
        return await self._execute(
            "list_relation_types",
            {"agent_id": agent_id, "name": name, "entity_type": entity_type},
        )

    async def recall_graph(
        self,
        agent_id: str,
        limit: Optional[int] = None,
    ) -> TransactionResult:
        """Fetch the stored graph, optionally limiting returned entities."""
        return await self._execute(
            "recall_graph",
            {"agent_id": agent_id, "limit": limit},
        )

    async def invoke(
        self,
        agent_id: str,
        method: str,
        args: Optional[Mapping[str, Any]] = None,
    ) -> TransactionResult:
        sent: dict[str, Any] = {"agent_id": agent_id}
        for key, value in (args or {}).items():
            if key != "agent_id":
                sent[key] = value
        return await self._execute(method, sent)

    async def tools(self) -> TransactionResult:
        async def on_bridge() -> TransactionResult:
            http_client = self._client._http_client
            if self._contract_id_explicit and self._contract_id is not None:
                contract_id = self._contract_id
            else:
                contract_id = await WeilClient.get_applet_id_for_name(http_client, self._svc_name)
            return await WeilClient.query_contract(http_client, contract_id, "tools", "{}")

        return await _on_bridge(on_bridge())


def _coerce_client(owner: Any) -> WeilClient:
    if isinstance(owner, WeilClient):
        return owner
    get_client = getattr(owner, "_get_client", None)
    if callable(get_client):
        client = get_client()
        if isinstance(client, WeilClient):
            return client
    raise TypeError("Pensieve requires a WeilClient or WeilAgent-like owner")
