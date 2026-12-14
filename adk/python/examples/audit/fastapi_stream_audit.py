#!/usr/bin/env python3

from __future__ import annotations

import os
from contextlib import asynccontextmanager
from hashlib import sha256
from typing import Optional

from fastapi import FastAPI, HTTPException, Request
from pydantic import BaseModel, Field


from coincurve import PrivateKey, ecdsa

import sys
from pathlib import Path

# Allow importing local packages when run from the repository root or examples/.
sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import weil_ai


identity = "weil_xxx"

# Example implementation: it reads the agent's secret key from an environment
# variable. Provide your own to match wherever you keep that key (an env var,
# a KMS, Vault, ...); it just has to return the signature for ``message``.
def get_signature(message: bytes) -> str:
    """Sign an agent authentication challenge."""
    auth_key_hex = os.environ["WEIL_AGENT_SECRET_KEY"]
    key_bytes = bytes.fromhex(auth_key_hex)
    auth_key = PrivateKey(key_bytes)
    digest = sha256(message).digest()
    der_signature = auth_key.sign(digest, hasher=None)
    signature = ecdsa.der_to_cdata(der_signature)
    compact = ecdsa.serialize_compact(signature)
    return compact.hex()


agent = weil_ai.WeilAgent(
    None,
    identity=identity,
    auth_signer=get_signature,
    sentinel_host="https://sentinel.weilliptic.ai",
    verify=True,
)


class OrderIn(BaseModel):
    sku: str = Field(min_length=1)
    quantity: int = Field(gt=0)
    notes: Optional[str] = None


class QuoteOut(BaseModel):
    sku: str
    quantity: int
    estimated_total: float


#@agent.stream_audit("audits")
async def calculate_quote(sku: str, quantity: int) -> QuoteOut:
    price = 19.99 if sku.lower() == "notebook" else 9.99
    return QuoteOut(
        sku=sku,
        quantity=quantity,
        estimated_total=round(price * quantity, 2),
    )


@asynccontextmanager
async def lifespan(app: FastAPI):
    try:
        yield
    finally:
        await agent.close()


app = FastAPI(title="Weil Stream Audit FastAPI Example", lifespan=lifespan)


@app.get("/health")
async def health():
    return {"ok": True}


@app.post("/orders")
@agent.stream_audit()
async def create_order(order: OrderIn, request: Request):
    quote = await calculate_quote(order.sku, order.quantity)
    return {
        "accepted": True,
        "order": order,
        "quote": quote,
        "path": request.url.path,
    }


@app.get("/quote", response_model=QuoteOut)
@agent.stream_audit()
async def quote(sku: str, quantity: int):
    if quantity <= 0:
        raise HTTPException(status_code=400, detail="quantity must be positive")
    return await calculate_quote(sku, quantity)
