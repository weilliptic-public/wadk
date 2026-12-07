#!/usr/bin/env python3
"""LangChain agent with Weil audit, tracing, and Pensieve memory tools."""

import json
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import weil_ai
import weil_ai.langchain
from langchain_core.tools import tool
from langchain_openai import ChatOpenAI

WALLET = Path(__file__).resolve().parents[2] / "wallet.wc"


@tool
def calculator(expression: str) -> str:
    """Evaluate a simple expression such as `12 * 4`."""
    parts = expression.split()
    if len(parts) != 3:
        return "Use: <number> <operator> <number>"
    left, operator, right = parts
    operations = {
        "+": lambda a, b: a + b,
        "-": lambda a, b: a - b,
        "*": lambda a, b: a * b,
        "/": lambda a, b: a / b,
    }
    if operator not in operations:
        return f"Unsupported operator: {operator}"
    try:
        return str(operations[operator](float(left), float(right)))
    except ValueError:
        return "Both values must be numbers."


@weil_ai.agent(WALLET)
def create_agent():
    model = ChatOpenAI(
        model=os.environ.get("OPENAI_MODEL", "gpt-4o-mini"),
        api_key=os.environ["OPENAI_API_KEY"],
    )
    return weil_ai.langchain.create_agent(
        model=model,
        tools=[calculator],
        system_prompt="Use the calculator for arithmetic. Use memory tools when the user asks you to remember or recall a fact.",
    )


if __name__ == "__main__":
    agent = create_agent()
    result = agent.invoke(
        {"messages": [{"role": "user", "content": "What is 12 * 4?"}]}
    )
    print(result["messages"][-1].content)