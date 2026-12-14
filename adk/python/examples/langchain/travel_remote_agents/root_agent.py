#!/usr/bin/env python3
"""Root LangChain travel agent calling the remote hotel agent.

Run (from this folder, after starting remote_agent.py):
    uvicorn remote_agent:app --port 8124
    python root_agent.py
"""

from __future__ import annotations

import os
from hashlib import sha256
from typing import Any


from coincurve import PrivateKey, ecdsa

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

import weil_ai
import weil_ai.langchain as weil_langchain
from langchain_core.tools import tool
from langchain_openai import ChatOpenAI


MODEL = "gpt-5.1"
API_KEY = os.environ.get("OPENAI_API_KEY", "")
ROOT_IDENTITY = os.environ["WEIL_ROOT_IDENTITY"]
VERIFY_SENTINEL_TLS = True

HOTEL_AGENT_URL = "http://127.0.0.1:8124"


@tool
def ask_hotel_agent(city: str) -> str:
    """Ask the remote hotel agent to find hotels in a city."""
    return root_agent.remote(HOTEL_AGENT_URL).run(f"Find hotels in {city}.")


# Example implementation: it reads the agent's secret key from an environment
# variable. Provide your own to match wherever you keep that key (an env var,
# a KMS, Vault, ...); it just has to return the signature for ``message``.
def get_signature(message: bytes) -> str:
    """Sign an agent authentication challenge."""
    auth_key_hex = os.environ["WEIL_ROOT_SECRET_KEY"]
    key_bytes = bytes.fromhex(auth_key_hex)
    auth_key = PrivateKey(key_bytes)
    digest = sha256(message).digest()
    der_signature = auth_key.sign(digest, hasher=None)
    signature = ecdsa.der_to_cdata(der_signature)
    compact = ecdsa.serialize_compact(signature)
    return compact.hex()

@weil_ai.agent(
    identity=ROOT_IDENTITY,
    auth_signer=get_signature,
    verify=VERIFY_SENTINEL_TLS,
)
def build_root_agent() -> Any:
    return weil_langchain.create_agent(
        model=ChatOpenAI(model=MODEL, temperature=0, api_key=API_KEY),
        tools=[ask_hotel_agent],
        pensieve=True,
        name="travel_planner",
        system_prompt=(
            "You are a travel planner. Use ask_hotel_agent to get hotels, "
            "then answer the user."
        ),
    )


root_agent = build_root_agent()


if __name__ == "__main__":
    result = root_agent.invoke(
        {"messages": [{"role": "user", "content": "Find hotels in Tokyo."}]}
    )
    print(result["messages"][-1].content)
