"""WeilClient and WeilContractClient for executing applet methods on WeilChain."""

from __future__ import annotations

import asyncio
import concurrent.futures
import contextvars
import dataclasses
import functools
import inspect
import json
import threading
from collections.abc import Mapping
from typing import Any, AsyncIterator, Awaitable, Callable, Generic, Optional, TypeVar, Union

import httpx

from .api.platform_api import PlatformApi
from .api.request import SubmitTxnRequest, Transaction, UserTransaction, Verifier
from .constants import (
    AGENT_REGISTRY_APPLET_SVC_NAME,
    AUDIT_APPLET_SVC_NAME,
    DEFAULT_CONCURRENCY,
    PUBLISHER_APPLET_SVC_NAME,
    SENTINEL_HOST,
)
from .contract import ContractId
from .streaming import ByteStream
from .transaction import (
    BaseTransaction,
    OrgContext,
    TransactionHeader,
    TransactionResult,
)
from .utils import (
    _sign_agent_auth,
    auth_message,
    current_time_millis,
    hash_sha256,
    parse_challenge,
    timestamp,
)
from .wallet import SelectedAccount, Wallet


def _org_context(org_info: Any) -> Optional[OrgContext]:
    """Map the wallet-file ``OrgInfo`` onto the wire shape the node expects.

    ``purpose`` is intentionally dropped -- it is advisory metadata resolved
    from the Identity contract at runtime, not part of the signed claim. An
    empty subgroup is normalized to ``None`` so that org-level membership
    always produces one digest, never two.
    """
    if org_info is None:
        return None
    subgroup = getattr(org_info, "subgroup", None)
    return OrgContext(
        org=org_info.name,
        subgroup=subgroup if subgroup else None,
    )

_sync_loop: Optional[asyncio.AbstractEventLoop] = None
_sync_loop_lock = threading.Lock()
_NO_REQUEST_PAYLOAD = object()


def _get_sync_loop() -> asyncio.AbstractEventLoop:
    global _sync_loop
    with _sync_loop_lock:
        if _sync_loop is None or _sync_loop.is_closed():
            loop = asyncio.new_event_loop()
            threading.Thread(
                target=loop.run_forever, name="weil-wallet-sync-loop", daemon=True
            ).start()
            _sync_loop = loop
        return _sync_loop


def _run_sync(coro: Any) -> Any:
    loop = _get_sync_loop()
    try:
        running = asyncio.get_running_loop()
    except RuntimeError:
        running = None

    if running is loop:
        ctx = contextvars.copy_context()
        with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
            return pool.submit(ctx.run, asyncio.run, coro).result()

    return asyncio.run_coroutine_threadsafe(coro, loop).result()


def _jsonable(value: Any) -> Any:
    try:
        from fastapi.encoders import jsonable_encoder
    except Exception:
        jsonable_encoder = None

    if jsonable_encoder is not None:
        try:
            return jsonable_encoder(value)
        except Exception:
            pass

    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return _jsonable(dataclasses.asdict(value))

    model_dump = getattr(value, "model_dump", None)
    if callable(model_dump):
        try:
            return model_dump(mode="json")
        except TypeError:
            return model_dump()

    dict_method = getattr(value, "dict", None)
    if callable(dict_method):
        try:
            return dict_method()
        except Exception:
            pass

    if isinstance(value, Mapping):
        return {str(k): _jsonable(v) for k, v in value.items()}

    if isinstance(value, (list, tuple, set, frozenset)):
        return [_jsonable(v) for v in value]

    if isinstance(value, (str, int, float, bool)) or value is None:
        return value

    return repr(value)


def _decode_body_bytes(body: bytes) -> Any:
    if not body:
        return {}
    try:
        text = body.decode("utf-8")
    except UnicodeDecodeError:
        return body.hex()
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return text


def _is_starlette_request(value: Any) -> bool:
    try:
        from starlette.requests import Request
    except Exception:
        Request = None

    if Request is not None and isinstance(value, Request):
        return True

    return (
        value.__class__.__module__ == "starlette.requests"
        and value.__class__.__name__ == "Request"
    )


async def _extract_fastapi_request_payload(request: Any) -> Any:
    content_type = request.headers.get("content-type", "").split(";", 1)[0].lower()

    if content_type == "application/json" or content_type.endswith("+json"):
        try:
            return _jsonable(await request.json())
        except Exception:
            return _decode_body_bytes(await request.body())

    if content_type in ("application/x-www-form-urlencoded", "multipart/form-data"):
        form = await request.form()
        return {key: _jsonable(value) for key, value in form.multi_items()}

    return _decode_body_bytes(await request.body())


_T = TypeVar("_T")


async def _on_bridge(coro: Any) -> Any:
    """Run *coro* on the bridge loop and return its result.

    The caller's own loop keeps running while it waits: the coroutine is handed
    to the bridge loop's thread and awaited as a future, unlike ``_run_sync``,
    which blocks the calling thread. Cancelling the caller cancels the
    coroutine too. Code running on the bridge loop must never block on it (for
    example through ``_run_sync``), or whatever it waits for can never run.
    """
    bridge = _get_sync_loop()
    if asyncio.get_running_loop() is bridge:
        return await coro
    return await asyncio.wrap_future(asyncio.run_coroutine_threadsafe(coro, bridge))


class _BridgeLocal(Generic[_T]):
    """An asyncio-bound object that lives only on the bridge loop.

    Built the first time it is used there, and again if the bridge loop is
    ever replaced. Only code running on the bridge loop may use it, so it
    needs no thread lock.
    """

    def __init__(self, factory: Callable[[], _T]) -> None:
        self._factory = factory
        self._loop: Optional[asyncio.AbstractEventLoop] = None
        self._value: Optional[_T] = None

    def get(self) -> _T:
        loop = asyncio.get_running_loop()
        if loop is not _get_sync_loop():
            raise RuntimeError(
                "this object belongs to the bridge loop; run the code that uses "
                "it through _on_bridge()"
            )
        if self._loop is not loop:
            self._value = self._factory()
            self._loop = loop
        return self._value  # type: ignore[return-value]

    def reset(self) -> Optional[_T]:
        """Forget the instance and return it, so the next use builds a new one."""
        value, self._value, self._loop = self._value, None, None
        return value


class _BridgeHttpClient:
    """Stands in for the pooled ``httpx.AsyncClient``, from any event loop.

    Each request runs on the bridge loop, where the one real client lives, so
    its pooled connections only ever belong to that loop. Only the request
    coroutines (``post``, ``get``, ``request``, ``send`` ...) are offered; a
    response is read in full before it is handed back.
    """

    def __init__(self, client: _BridgeLocal[httpx.AsyncClient]) -> None:
        self._client = client

    def __getattr__(self, name: str) -> Any:
        if not inspect.iscoroutinefunction(getattr(httpx.AsyncClient, name, None)):
            raise AttributeError(
                f"{name!r} is not offered by the bridged HTTP client; "
                "only its request coroutines are"
            )

        async def call(*args: Any, **kwargs: Any) -> Any:
            async def on_bridge() -> Any:
                return await getattr(self._client.get(), name)(*args, **kwargs)

            return await _on_bridge(on_bridge())

        return call


class WeilClient:
    """High-level client for WeilChain applet methods.

    Holds an HTTP client, a signer Wallet, and a concurrency limiter. The HTTP
    client, the limiter and the locks live on the bridge loop, a background
    loop that never closes, and every request is run there (see
    ``_on_bridge``). So one WeilClient can be used from any loop, including a
    fresh loop per call, its connections are reused across all of them, and
    the limit applies to the whole client.
    """

    def __init__(
        self,
        wallet: Wallet,
        concurrency: Optional[int] = None,
        *,
        sentinel_host: Optional[str] = SENTINEL_HOST,
        verify: bool = True,
    ) -> None:
        """Create a WeilClient.

        Args:
            wallet: Signing wallet (holds the private key).
            concurrency: Max concurrent in-flight requests. Defaults to
                ``DEFAULT_CONCURRENCY``.
            sentinel_host: Base URL of the Sentinel node. Defaults to the
                production endpoint.
            verify: Whether to verify TLS certificates. Set this to ``False``
                only for development hosts with self-signed certificates.
        """
        self._wallet = wallet
        self._concurrency = (
            concurrency if concurrency is not None else DEFAULT_CONCURRENCY
        )
        self._sentinel_host = sentinel_host or SENTINEL_HOST
        self._verify = verify
        # These live on the bridge loop; only code run through _on_bridge may
        # use them.
        self._bridge_semaphore: _BridgeLocal[asyncio.Semaphore] = _BridgeLocal(
            lambda: asyncio.Semaphore(self._concurrency)
        )
        self._bridge_http: _BridgeLocal[httpx.AsyncClient] = _BridgeLocal(
            lambda: type(self)._new_http_client(self._sentinel_host, self._verify)
        )
        self._bridge_audit_contract_id_lock: _BridgeLocal[asyncio.Lock] = _BridgeLocal(
            asyncio.Lock
        )
        self._bridge_publisher_contract_id_lock: _BridgeLocal[asyncio.Lock] = _BridgeLocal(
            asyncio.Lock
        )
        self._bridged_http_client = _BridgeHttpClient(self._bridge_http)
        self._audit_contract_id: Optional[ContractId] = None
        self._publisher_contract_ids: dict[str, ContractId] = {}
        self._agent_registry_contract_id: Optional[ContractId] = None

    @property
    def _remote_signing(self) -> bool:
        return self._wallet._masked

    @property
    def _http_client(self) -> Any:
        """The pooled Sentinel HTTP client; usable from any loop (requests run on the bridge)."""
        return self._bridged_http_client

    @property
    def _semaphore(self) -> asyncio.Semaphore:
        """The in-flight request limiter; only on the bridge loop."""
        return self._bridge_semaphore.get()

    @property
    def _audit_contract_id_lock(self) -> asyncio.Lock:
        return self._bridge_audit_contract_id_lock.get()

    @property
    def _publisher_contract_id_lock(self) -> asyncio.Lock:
        return self._bridge_publisher_contract_id_lock.get()

    async def _submit(
        self, payload: SubmitTxnRequest, *, is_non_blocking: bool
    ) -> TransactionResult:
        """Submit a signed transaction under the client's limit."""

        async def on_bridge() -> TransactionResult:
            async with self._semaphore:
                return await PlatformApi.submit_transaction(
                    payload, self._bridge_http.get(), is_non_blocking=is_non_blocking
                )

        return await _on_bridge(on_bridge())

    async def _submit_reading_all(self, payload: SubmitTxnRequest) -> list[bytes]:
        """Submit a signed transaction and return its response body's chunks."""

        async def on_bridge() -> list[bytes]:
            async with self._semaphore:
                return [
                    chunk
                    async for chunk in PlatformApi.submit_transaction_with_streaming(
                        payload, self._bridge_http.get(), is_non_blocking=False
                    )
                ]

        return await _on_bridge(on_bridge())

    @staticmethod
    def _new_http_client(
        sentinel_host: Optional[str] = SENTINEL_HOST,
        verify: bool = True,
    ) -> httpx.AsyncClient:
        return httpx.AsyncClient(
            base_url=(sentinel_host or SENTINEL_HOST).rstrip("/"),
            verify=verify,
            timeout=60.0,
        )

    @classmethod
    def from_wallet_file(
        cls,
        path: Any,
        concurrency: Optional[int] = None,
        *,
        secure: bool = False,
        require_lock: bool = True,
        harden_process: bool = True,
        sentinel_host: Optional[str] = SENTINEL_HOST,
        verify: bool = True,
    ) -> "WeilClient":
        """Create a WeilClient from a wallet.wc file.

        Convenience wrapper around Wallet.from_wallet_file + WeilClient().
        No sentinel connection required for wallet construction.

        Args:
            path: Path to the wallet.wc file.
            concurrency: Max concurrent in-flight requests.
            sentinel_host: Base URL of the Sentinel node.
            verify: Whether to verify TLS certificates.
        """
        wallet = Wallet.from_wallet_file(
            path,
            secure=secure,
            require_lock=require_lock,
            harden_process=harden_process,
        )
        return cls(wallet, concurrency, sentinel_host=sentinel_host, verify=verify)

    @classmethod
    async def from_identity(
        cls,
        identity: str,
        *,
        auth_signer: Callable[[bytes], Union[str, Awaitable[str]]],
        concurrency: Optional[int] = None,
        sentinel_host: Optional[str] = SENTINEL_HOST,
        verify: bool = True,
        secure: bool = False,
        require_lock: bool = True,
        harden_process: bool = True,
    ) -> "WeilClient":
        """Create a WeilClient from an agent identity.

        By default the lookup returns a masked wallet and Sentinel signs transactions.
        ``secure=True`` fetches the unmasked wallet over native
        HTTPS into secure memory — the secret key is derived in mlocked memory
        and signing is done locally, same as a wallet file with ``secure=True``.

        Args:
            identity: Agent identity whose wallet should be resolved.
            auth_signer: Signs wallet lookup and remote signing requests. Returns
                the hex of the 64-byte compact secp256k1 signature (``r || s``)
                over the SHA-256 of the supplied message.
            concurrency: Max concurrent in-flight Sentinel requests.
            sentinel_host: Base URL of the Sentinel node.
            verify: Whether to verify TLS certificates.
            secure: Fetch the unmasked wallet into native secure memory so
                transactions are signed locally.
            require_lock: With ``secure=True``, fail if secure memory cannot be locked.
            harden_process: With ``secure=True``, disable core dumps before loading keys.
        """
        if secure:
            wallet = await Wallet.from_secure_identity(
                identity,
                auth_signer=auth_signer,
                sentinel_host=sentinel_host or SENTINEL_HOST,
                verify=verify,
                require_lock=require_lock,
                harden_process=harden_process,
            )
        else:
            wallet = await cls.get_agent_wallet(
                identity,
                auth_signer=auth_signer,
                sentinel_host=sentinel_host,
                verify=verify,
            )
        return cls(wallet, concurrency, sentinel_host=sentinel_host, verify=verify)

    # ── Multi-account management ───────────────────────────────────────────────

    async def set_account(self, selected: SelectedAccount) -> None:
        """Switch the active account used for signing.

        Also drops the cached audit, publisher and agent_registry contract ids —
        each is pinned to whichever account's home pod resolved it (see
        _get_audit_contract_id), so a stale entry from the previous account must
        not leak into calls made under the new one.

        Raises:
            IndexError: If the index is out of bounds.
        """
        self._wallet.set_index(selected)

        async def on_bridge() -> None:
            async with self._audit_contract_id_lock:
                self._audit_contract_id = None
            async with self._publisher_contract_id_lock:
                self._publisher_contract_ids.clear()
            self._agent_registry_contract_id = None

        await _on_bridge(on_bridge())

    async def derived_account_count(self) -> int:
        """Return the number of BIP32 HD-derived accounts in the wallet."""
        return self._wallet.derived_account_count()

    async def external_account_count(self) -> int:
        """Return the number of externally added accounts in the wallet."""
        return self._wallet.external_account_count()

    def to_contract_client(self, contract_id: ContractId) -> "WeilContractClient":
        """Create a WeilContractClient bound to a specific ContractId."""
        return WeilContractClient(contract_id=contract_id, client=self)

    @staticmethod
    async def query_contract(
        http_client: httpx.AsyncClient,
        contract_id: ContractId,
        method: str,
        method_args: str = "{}",
        *,
        wallet_addr: str = "",
        is_non_blocking: bool = False,
    ) -> TransactionResult:
        """Call a contract method without signing, and return the raw result.

        The transaction carries no public key and no signature, so use it only
        for methods that change no state.
        """
        header = TransactionHeader(
            nonce=int(current_time_millis()),
            public_key="",
            from_addr=wallet_addr,
            to_addr=wallet_addr,
            weilpod_counter=contract_id.pod_counter(),
        )
        args = {
            "contract_address": contract_id,
            "contract_method": method,
            "contract_input_bytes": method_args,
            "should_hide_args": True,
        }
        payload = WeilClient._build_submit_payload("", BaseTransaction(header=header), args)
        return await PlatformApi.submit_transaction(
            payload, http_client, is_non_blocking=is_non_blocking
        )

    @staticmethod
    async def get_applet_id_for_name(
        http_client: httpx.AsyncClient,
        name: str,
        *,
        wallet_address: Optional[str] = None,
    ) -> ContractId:
        """Resolve a service name to its ContractId via the Sentinel API.

        Args:
            name: The registered applet service name (e.g. ``"auditor"``).
            wallet_address: Optional wallet address used to route resolution to
                its home pod.


        Returns:
            The ContractId for the named applet.

        Raises:
            RuntimeError: If the Sentinel API returns an error response.
        """
        payload = {"svc_name": name}
        if wallet_address is not None:
            payload["wallet_address"] = wallet_address
        resp = await http_client.post(
            "/get_applet_address",
            json=payload,
        )
        resp.raise_for_status()
        data = resp.json()
        if "Ok" in data:
            return ContractId(data["Ok"])
        raise RuntimeError(f"get_applet_address failed: {data.get('Err', data)}")

    @classmethod
    async def get_agent_wallet(
        cls,
        identity: str,
        *,
        auth_signer: Callable[[bytes], Union[str, Awaitable[str]]],
        sentinel_host: Optional[str] = SENTINEL_HOST,
        verify: bool = True,
    ) -> Wallet:
        """Fetch the masked wallet registered for an agent identity.

        Sentinel returns a public-only wallet and signs transactions. For a
        secure-memory wallet use :meth:`from_identity` with ``secure=True``.

        Args:
            identity: Agent identity whose wallet should be resolved.
            auth_signer: Sync or async signer for wallet lookup and remote signing
                requests. A sync signer runs in a worker thread. Returns the hex
                of the 64-byte compact secp256k1 signature (``r || s``) over the
                SHA-256 of the supplied message.
            sentinel_host: Base URL of the Sentinel node.
            verify: Whether to verify TLS certificates.
        """
        if not callable(auth_signer):
            raise TypeError("auth_signer must be callable.")
        async with cls._new_http_client(sentinel_host, verify) as http_client:
            challenge = parse_challenge(await http_client.post(
                "/get_agent_wallet_challenge", json={"identity": identity}
            ))
            message = auth_message(identity, challenge)
            signature = await _sign_agent_auth(auth_signer, message)
            payload: dict[str, Any] = {
                "identity": identity,
                "challenge": challenge,
                "signature": signature,
                "remote_sign": True,
            }
            resp = await http_client.post(
                "/get_agent_wallet",
                json=payload,
            )


        if not resp.is_success:
            try:
                error = resp.json()
            except json.JSONDecodeError:
                error = None
            message = (
                error.get("message") if isinstance(error, dict) else "no message"
            )
            raise RuntimeError(
                f"agent wallet lookup failed: HTTP {resp.status_code}: {message}"
            )

        try:
            result = resp.json()
        except json.JSONDecodeError:
            body = resp.text.strip()
            raise RuntimeError(
                f"agent wallet lookup failed: non-JSON response "
                f"(HTTP {resp.status_code}, {len(body)} bytes)"
            )


        if isinstance(result, dict) and result.get("type") == "wallet":
            wallet = Wallet.from_wallet_json(result, masked=True)
        elif isinstance(result, str):
            wallet_json = result.strip()
            if not wallet_json:
                raise RuntimeError("agent wallet not found for identity")
            wallet = Wallet.from_wallet_json(wallet_json, masked=True)
        else:
            raise RuntimeError(
                f"agent wallet lookup failed: unexpected response type {type(result).__name__}"
            )

        wallet._agent_id = identity
        wallet._auth_signer = auth_signer
        return wallet

    def wallet_addr(self) -> str:
        """Return the sentinel-minted 72-char hex account address."""
        return self._wallet.get_address()

    async def sign_message(self, payload: dict[str, Any]) -> str:
        """Return the wallet signature produced by Sentinel for the payload.

        The agent auth signer signs the request challenge, which contains
        ``REMOTE_SIGN:``, the UTF-8 agent ID, the unsigned 8-byte big-endian
        Unix time in milliseconds, and the SHA-256 digest of the raw payload JSON.
        """
        agent_id = self._wallet._agent_id
        auth_signer = self._wallet._auth_signer
        if agent_id is None or auth_signer is None:
            raise RuntimeError(
                "Remote signing requires an identity and auth_signer. "
                "Use from_identity() or get_agent_wallet()."
            )

        payload_json = json.dumps(
            payload,
            separators=(",", ":"),
            sort_keys=True,
            ensure_ascii=False,
            allow_nan=False,
        )
        request_time = timestamp()
        challenge = (
            b"REMOTE_SIGN:"
            + agent_id.encode("utf-8")
            + request_time.to_bytes(8, "big")
            + hash_sha256(payload_json.encode("utf-8"))
        )
        challenge_signature = await _sign_agent_auth(auth_signer, challenge)
        # Embed the exact payload bytes so Sentinel can hash the raw JSON object.
        body = (
            f'{{"identity":{json.dumps(agent_id)},'
            f'"timestamp":{request_time},'
            f'"signature":{json.dumps(challenge_signature)},'
            f'"payload":{payload_json}}}'
        ).encode("utf-8")

        resp = await self._http_client.post(
            "/sign_payload", content=body, headers={"Content-Type": "application/json"}
        )
        resp.raise_for_status()
        try:
            data = resp.json()
        except json.JSONDecodeError:
            body = resp.text.strip()
            if len(body) == 128:
                try:
                    bytes.fromhex(body)
                except ValueError:
                    pass
                else:
                    return body
            raise RuntimeError(
                f"remote signing failed: non-JSON response "
                f"(HTTP {resp.status_code}): {body}"
            )
        if not isinstance(data, dict):
            raise RuntimeError(
                f"remote signing failed: unexpected response type {type(data).__name__}"
            )

        txn_signature = data.get("signature")
        if txn_signature is None:
            raise RuntimeError("remote signing failed: response missing signature")
        return txn_signature

    async def execute(
        self,
        contract_id: ContractId,
        method_name: str,
        method_args: str,
        should_hide_args: bool = True,
        is_non_blocking: bool = False,
    ) -> TransactionResult:
        """Execute a contract method and return the transaction result."""
        return await self.to_contract_client(contract_id).execute(
            method_name, method_args, should_hide_args, is_non_blocking
        )

    async def execute_with_streaming(
        self,
        contract_id: ContractId,
        method_name: str,
        method_args: str,
    ) -> ByteStream:
        """Execute a contract method and return a streaming response."""
        return await self.to_contract_client(contract_id).execute_with_streaming(
            method_name, method_args
        )

    async def _get_audit_contract_id(self) -> ContractId:
        """Resolve and cache the audit applet contract address from the Sentinel API.

        Sends the caller's own ``wallet_address`` alongside ``svc_name`` so
        Sentinel pins resolution to that wallet's home weilpod (derived
        server-side from the pod counter embedded in the address) instead of
        falling back to a random pod in its region. Without this,
        ``validate_and_persist_receipt`` can land on a pod whose local
        ``identity::<org>`` copy never saw this wallet's membership.
        """
        if self._audit_contract_id is not None:
            return self._audit_contract_id

        async def on_bridge() -> ContractId:
            async with self._audit_contract_id_lock:
                if self._audit_contract_id is not None:
                    return self._audit_contract_id
                resp = await self._bridge_http.get().post(
                    "/get_applet_address",
                    json={
                        "svc_name": AUDIT_APPLET_SVC_NAME,
                        "wallet_address": self.wallet_addr(),
                    },
                )
                resp.raise_for_status()
                data = resp.json()
                if "Ok" in data:
                    self._audit_contract_id = ContractId(data["Ok"])
                    return self._audit_contract_id
                raise RuntimeError(f"get_applet_address failed: {data.get('Err', data)}")

        return await _on_bridge(on_bridge())

    def _publisher_svc_name_for_wallet_org(self) -> str:
        org = self._wallet.org
        if org is None or not org.name:
            raise RuntimeError(
                "stream_audit requires a wallet linked to an organization"
            )
        return f"publisher::{org.name}"

    async def _get_publisher_contract_id(
        self,
        svc_name: str = PUBLISHER_APPLET_SVC_NAME,
    ) -> ContractId:
        """Resolve and cache a publisher applet contract address."""
        cached = self._publisher_contract_ids.get(svc_name)
        if cached is not None:
            return cached

        async def on_bridge() -> ContractId:
            async with self._publisher_contract_id_lock:
                if svc_name in self._publisher_contract_ids:
                    return self._publisher_contract_ids[svc_name]
                contract_id = await self.get_applet_id_for_name(
                    self._bridge_http.get(),
                    svc_name,
                    wallet_address=self.wallet_addr(),
                )
                self._publisher_contract_ids[svc_name] = contract_id
                return contract_id

        return await _on_bridge(on_bridge())

    async def _get_agent_registry_contract_id(self) -> ContractId:
        """Resolve and cache ``agent_registry::weil`` on this wallet's home pod."""
        if self._agent_registry_contract_id is not None:
            return self._agent_registry_contract_id

        async def on_bridge() -> ContractId:
            self._agent_registry_contract_id = await self.get_applet_id_for_name(
                self._bridge_http.get(),
                AGENT_REGISTRY_APPLET_SVC_NAME,
                wallet_address=self.wallet_addr(),
            )
            return self._agent_registry_contract_id

        return await _on_bridge(on_bridge())

    async def get_receipt_for_commit(self, commit_hash: str) -> Optional[str]:
        """Read back the receipt content currently persisted for ``commit_hash``.

        Returns None if nothing has been persisted for it yet.

        Used by the same-turn-commit-gap amend path to fetch the payload an
        agent-run mid-turn commit already shipped — with empty prompts/usage,
        since that commit landed before Stop had computed them — so it can be
        merged and re-persisted under the same commit hash.

        Raises:
            RuntimeError: If the applet returned an error, or the response
                could not be decoded.
        """
        contract_id = await self._get_audit_contract_id()
        method_args = json.dumps({"commit_hash": commit_hash})
        resp = await self.execute(
            contract_id, "get_receipt_for_commit", method_args, False, False
        )
        return self._parse_get_receipt_for_commit_result(resp.txn_result)

    @staticmethod
    def _parse_get_receipt_for_commit_result(txn_result: str) -> Optional[str]:
        """Decode the txn_result of a get_receipt_for_commit call.

        Returns the receipt content, or None when nothing is persisted for the
        commit.

        The value is double-wrapped: the platform puts every contract call's
        result in an ``{"Ok": ...}``/``{"Err": ...}`` envelope, and "Ok"'s value
        is itself the callee's return value *re-serialized to a JSON string*
        rather than embedded directly. So this needs two decode passes: unwrap
        the envelope, then parse the resulting string to reach the actual
        optional receipt.
        """
        try:
            envelope = json.loads(txn_result)
        except ValueError as e:
            raise RuntimeError(
                f"failed to parse get_receipt_for_commit response: {e}"
            ) from e

        ok_value = envelope
        if isinstance(envelope, dict):
            if "Err" in envelope:
                raise RuntimeError(
                    f"get_receipt_for_commit returned an error: {envelope['Err']}"
                )
            if "Ok" in envelope:
                ok_value = envelope["Ok"]

        inner = ok_value
        if ok_value is None:
            return None
        if isinstance(ok_value, str):
            try:
                inner = json.loads(ok_value)
            except ValueError as e:
                raise RuntimeError(
                    f"failed to parse get_receipt_for_commit inner value: {e}"
                ) from e

        if inner is None:
            return None
        if isinstance(inner, str):
            return inner
        raise RuntimeError(f"unexpected get_receipt_for_commit payload shape: {inner}")

    async def _submit_audit(self, log: str) -> TransactionResult:
        """Submit an audit log entry to the blockchain."""
        contract_id = await self._get_audit_contract_id()
        org = self._wallet.org
        org_name = org.name if org else None
        subgroup = org.subgroup if org else None
        method_args = json.dumps({"log": log, "org": org_name, "subgroup": subgroup})

        return await self.to_contract_client(contract_id).execute(
            "audit", method_args, False, True
        )

    async def record_agent_token_usage(
        self, model: str, usage: Mapping[str, int], timestamp: str
    ) -> Optional[TransactionResult]:
        """Record one model call's token usage on ``agent_registry::weil``.

        The applet is resolved with this wallet's address, so the call lands on
        the wallet's home pod. ``usage`` is agent_registry's ``TokenUsage``
        (``input_tokens`` / ``output_tokens``). ``timestamp`` is the UTC
        ISO-8601 time the model response arrived (e.g.
        ``2026-11-15T10:02:11.123Z``). Returns None without submitting when the
        wallet is not linked to an organization.
        """
        org = self._wallet.org
        if org is None or not org.name:
            return None
        contract_id = await self._get_agent_registry_contract_id()
        method_args = json.dumps(
            {
                "org": org.name,
                "subgroup": org.subgroup or None,
                "model": model,
                "usage": {
                    "input_tokens": int(usage.get("input_tokens", 0)),
                    "output_tokens": int(usage.get("output_tokens", 0)),
                },
                "timestamp": timestamp,
            }
        )
        return await self.to_contract_client(contract_id).execute(
            "record_agent_token_usage", method_args, False, True
        )

    def audit(self, log: Optional[str] = None) -> Any:
        """Submit an audit log entry, or use as a decorator factory.

        Direct call::

            await client.audit("log string")

        Decorator usage::

            @client.audit()
            async def handler(...): ...

        The decorator builds a JSON entry from the wrapped call arguments and
        submits it before the handler runs.
        """
        if log is not None:
            return self._submit_audit(log)

        def decorator(func: Callable) -> Callable:
            sig = inspect.signature(func)

            @functools.wraps(func)
            async def wrapper(*args: Any, **kwargs: Any) -> Any:
                bound = sig.bind(*args, **kwargs)
                payload = {
                    name: value
                    for name, value in bound.arguments.items()
                    if name not in ("self", "cls")
                }
                await self._submit_audit(json.dumps(payload, default=repr))
                return await func(*args, **kwargs)

            return wrapper

        return decorator

    async def _stream_audit_payload(
        self,
        sig: inspect.Signature,
        args: tuple[Any, ...],
        kwargs: dict[str, Any],
    ) -> str:
        bound = sig.bind(*args, **kwargs)
        payload = {
            name: value
            for name, value in bound.arguments.items()
            if name not in ("self", "cls")
        }

        request_payload = await self._extract_request_payload(payload.values())
        if request_payload is not _NO_REQUEST_PAYLOAD:
            return json.dumps(_jsonable(request_payload), default=repr)
        return json.dumps(_jsonable(payload), default=repr)

    @staticmethod
    async def _extract_request_payload(values: Any) -> Any:
        for value in values:
            if _is_starlette_request(value):
                return await _extract_fastapi_request_payload(value)

        return _NO_REQUEST_PAYLOAD

    def stream_audit(self, topic: str) -> Callable[[Callable], Callable]:
        """Publish wrapped-call arguments to ``publisher::<wallet org>``.

        The wrapped function may be sync or async. The publisher applet address
        is resolved from the wallet's organization and cached per service name.
        """
        if not topic:
            raise ValueError("stream_audit topic must be non-empty")

        def decorator(func: Callable) -> Callable:
            sig = inspect.signature(func)

            if inspect.iscoroutinefunction(func):

                @functools.wraps(func)
                async def async_wrapper(*args: Any, **kwargs: Any) -> Any:
                    payload = await self._stream_audit_payload(sig, args, kwargs)
                    await self.publish(
                        topic,
                        payload,
                        svc_name=self._publisher_svc_name_for_wallet_org(),
                    )
                    return await func(*args, **kwargs)

                return async_wrapper

            @functools.wraps(func)
            def sync_wrapper(*args: Any, **kwargs: Any) -> Any:
                payload = _run_sync(self._stream_audit_payload(sig, args, kwargs))
                _run_sync(
                    self.publish(
                        topic,
                        payload,
                        svc_name=self._publisher_svc_name_for_wallet_org(),
                    )
                )
                return func(*args, **kwargs)

            return sync_wrapper

        return decorator

    async def create_topic(
        self,
        topic: str,
        description: str,
        retention_in_bytes: int,
    ) -> TransactionResult:
        """Create a publisher topic.

        The default publisher service is the platform publisher applet. Agents
        that publish through an organization-scoped applet should use
        :meth:`publish` with an explicit ``svc_name``.
        """
        contract_id = await self._get_publisher_contract_id()
        method_args = json.dumps(
            {
                "topic": topic,
                "description": description,
                "retention_in_bytes": retention_in_bytes,
            }
        )
        return await self.to_contract_client(contract_id).execute(
            "create_topic", method_args, False, False
        )

    async def publish(
        self,
        topic: str,
        payload: str,
        *,
        svc_name: str = PUBLISHER_APPLET_SVC_NAME,
    ) -> TransactionResult:
        """Publish a payload to a publisher topic.

        Args:
            topic: Target topic name.
            payload: String payload to publish.
            svc_name: Publisher service name to resolve before submitting.
        """
        contract_id = await self._get_publisher_contract_id(svc_name)
        method_args = json.dumps({"topic": topic, "payload": payload})
        return await self.to_contract_client(contract_id).execute(
            "publish", method_args, False, False
        )

    async def close(self) -> None:
        """Close the HTTP client. A later request opens a new one."""

        async def on_bridge() -> None:
            client = self._bridge_http.reset()
            if client is not None:
                await client.aclose()

        await _on_bridge(on_bridge())

    async def __aenter__(self) -> "WeilClient":
        """Enter async context: pre-resolve the audit applet address."""
        await self._get_audit_contract_id()
        return self

    async def __aexit__(self, *args: Any) -> None:
        """Exit async context: close the underlying HTTP client."""
        await self.close()

    @staticmethod
    def _build_submit_payload(
        signature: str,
        base_txn: BaseTransaction,
        args: dict[str, Any],
    ) -> SubmitTxnRequest:
        """Build the SubmitTxnRequest with fresh creation_time."""
        h = base_txn.header
        req_header = TransactionHeader(
            nonce=h.nonce,
            public_key=h.public_key,
            from_addr=h.from_addr,
            to_addr=h.to_addr,
            signature=signature,
            weilpod_counter=h.weilpod_counter,
            creation_time=int(current_time_millis()),
            salt=h.salt,
            # Must be carried across verbatim: the signature covers this, so
            # dropping it here would make the node recompute a different
            # digest and reject the transaction.
            org=h.org,
        )
        user_txn = UserTransaction(
            ty="SmartContractExecutor",
            contract_address=args["contract_address"],
            contract_method=args["contract_method"],
            contract_input_bytes=args["contract_input_bytes"],
            should_hide_args=args["should_hide_args"],
        )
        txn = Transaction(
            is_xpod=False,
            txn_header=req_header,
            verifier=Verifier(),
            user_txn=user_txn,
        )
        return SubmitTxnRequest(transaction=txn)


class WeilContractClient:
    """Per-contract client for calling methods on a single applet."""

    def __init__(self, contract_id: ContractId, client: WeilClient) -> None:
        """Bind a WeilClient to a specific contract.

        Args:
            contract_id: The target applet's ContractId.
            client: The parent WeilClient supplying the wallet and HTTP connection.
        """
        self._contract_id = contract_id
        self._client = client

    def wallet_addr(self) -> str:
        """Return the wallet address of the underlying client."""
        return self._client.wallet_addr()

    async def _sign_and_construct_txn(
        self, method_name: str, method_args: str, should_hide_args: bool
    ) -> tuple[BaseTransaction, str, dict]:
        """Build and sign the base transaction and execute args."""
        public_key = self._client._wallet.get_public_key()
        from_addr = self._client._wallet.get_address()
        to_addr = from_addr
        weilpod_counter = self._contract_id.pod_counter()
        public_key_hex = public_key.format(compressed=False).hex()

        args = {
            "contract_address": self._contract_id,
            "contract_method": method_name,
            "contract_input_bytes": method_args,
            "should_hide_args": should_hide_args,
        }

        nonce = int(current_time_millis())
        header = TransactionHeader(
            nonce=nonce,
            public_key=public_key_hex,
            from_addr=from_addr,
            to_addr=to_addr,
            weilpod_counter=weilpod_counter,
            # Stamp the wallet's active org before signing -- org is part of
            # the digest, so it must be set ahead of _sign_execute_args.
            org=_org_context(self._client._wallet.org),
        )

        signature = await self._sign_execute_args(header, args)
        header.set_signature(signature)

        base_txn = BaseTransaction(header=header)
        return base_txn, signature, args

    async def _sign_execute_args(
        self, txn_header: TransactionHeader, args: dict[str, Any]
    ) -> str:
        """Canonicalize and sign the execute payload."""
        user_txn = {
            "type": "SmartContractExecutor",
            "contract_address": str(args["contract_address"]),
            "contract_method": args["contract_method"],
            "contract_input_bytes": args["contract_input_bytes"],
            "should_hide_args": args["should_hide_args"],
        }
        payload = {
            "from_addr": txn_header.from_addr,
            "nonce": txn_header.nonce,
            "salt": txn_header.salt,
            "to_addr": txn_header.to_addr,
            "user_txn": user_txn,
        }
        # `org` is included **only when present**, mirroring the node's
        # compute_verify_digest_for_execute. This conditionality preserves
        # compatibility: a wallet with no active org produces exactly the bytes
        # it did before org existed, so already-signed transactions still
        # verify. Emitting "org": null unconditionally would change the digest
        # for every org-less transaction at once.
        if txn_header.org is not None:
            payload["org"] = txn_header.org.to_dict()
        if self._client._remote_signing:
            return await self._client.sign_message(payload)

        canonical = dict(sorted(payload.items()))
        json_str = json.dumps(canonical, separators=(",", ":"), sort_keys=True)
        return self._client._wallet.sign(json_str.encode("utf-8"))

    async def execute(
        self,
        method_name: str,
        method_args: str,
        should_hide_args: bool = True,
        is_non_blocking: bool = False,
    ) -> TransactionResult:
        """Execute an exported method (non-streaming)."""
        base_txn, signature, args = await self._sign_and_construct_txn(
            method_name, method_args, should_hide_args
        )
        payload = WeilClient._build_submit_payload(signature, base_txn, args)
        return await self._client._submit(payload, is_non_blocking=is_non_blocking)

    async def execute_with_streaming(
        self,
        method_name: str,
        method_args: str,
    ) -> ByteStream:
        """Execute an exported method and return a streaming response."""
        base_txn, signature, args = await self._sign_and_construct_txn(
            method_name, method_args, False
        )
        payload = WeilClient._build_submit_payload(signature, base_txn, args)

        async def stream() -> AsyncIterator[bytes]:
            # The request runs on the bridge loop, so its body is read there and
            # handed over whole; submit_transaction_with_streaming's POST reads
            # the full body before yielding anyway.
            for chunk in await self._client._submit_reading_all(payload):
                yield chunk

        return ByteStream(stream())
