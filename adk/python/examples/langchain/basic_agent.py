#!/usr/bin/env python3
"""LangChain agent with Weil audit, tracing, and Pensieve memory tools."""

import os
import re
from hashlib import sha256


from coincurve import PrivateKey, ecdsa

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import weil_ai
import weil_ai.langchain
from langchain_core.tools import tool
from langchain_openai import ChatOpenAI


@tool(parse_docstring=True)
def calculator(expression: str) -> str:
    """Evaluate arithmetic expressions with parentheses and standard operator precedence.

    Args:
        expression: Arithmetic expression using parentheses and +, -, *, /, e.g. '(12 + 4) * 2'.
    """
    if not re.fullmatch(r"(?!.*(?:\*\*|//))(?=.*\d)[\d\s.+\-*/()]+", expression):
        return "Use numbers, parentheses, and the operators +, -, *, /."
    try:
        return str(eval(expression, {"__builtins__": {}}))
    except ZeroDivisionError:
        return "Cannot divide by zero."
    except (SyntaxError, TypeError):
        return "Use numbers, parentheses, and the operators +, -, *, /."


# Example implementation: it reads the agent's secret key from an environment
# variable. Provide your own to match wherever you keep that key (an env var,
# a KMS, Vault, ...); it just has to return the signature for ``message``.
def get_signature(message: bytes) -> str:
    """Sign an agent authentication challenge."""
    auth_key_hex = os.environ.get("WEIL_AGENT_AUTH_KEY", "")
    key_bytes = bytes.fromhex(auth_key_hex)
    auth_key = PrivateKey(key_bytes)
    digest = sha256(message).digest()
    der_signature = auth_key.sign(digest, hasher=None)
    signature = ecdsa.der_to_cdata(der_signature)
    compact = ecdsa.serialize_compact(signature)
    return compact.hex()


@weil_ai.agent(
    identity=os.environ.get("WEIL_AGENT_IDENTITY", "weil_xxxxx"),
    auth_signer=get_signature,
    verify=True,
)
def create_agent():
    model = ChatOpenAI(
        model=os.environ.get("OPENAI_MODEL", "gpt-4o-mini"),
        api_key=os.environ["OPENAI_API_KEY"],
    )
    return weil_ai.langchain.create_agent(
        model=model,
        tools=[calculator],
        pensieve=True,
        system_prompt=(
            "You are a helpful personal assistant. Give practical, clear answers. "
            "Use available tools when they can help."
        ),
    )


if __name__ == "__main__":
    agent = create_agent()
    print("Chat with the agent. Type 'exit' to quit.")
    while query := input("You: ").strip():
        if query.lower() in {"exit", "quit"}:
            break
        result = agent.invoke({"messages": [{"role": "user", "content": query}]})
        print(f"Agent: {result['messages'][-1].content}")
