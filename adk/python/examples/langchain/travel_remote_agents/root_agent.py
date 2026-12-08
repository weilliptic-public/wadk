#!/usr/bin/env python3
"""Root LangChain travel agent calling the remote hotel agent.

Run (from this folder, after starting remote_agent.py):
    uvicorn remote_agent:app --port 8124
    python root_agent.py
"""

from __future__ import annotations

import os
import sys
from pathlib import Path
from typing import Any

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


@weil_ai.agent(identity=ROOT_IDENTITY, secret_key=os.environ["WEIL_ROOT_SECRET_KEY"], verify=VERIFY_SENTINEL_TLS)
def build_root_agent() -> Any:
    return weil_langchain.create_agent(
        model=ChatOpenAI(model=MODEL, temperature=0, api_key=API_KEY),
        tools=[ask_hotel_agent],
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
