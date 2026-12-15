import os
from hashlib import sha256


from coincurve import PrivateKey, ecdsa

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

import weil_ai
import weil_ai.langchain as weil_langchain
from langchain_core.tools import tool
from langchain_openai import ChatOpenAI


@tool
@weil_ai.secured_user("engg.weil")
def add(a: int, b: int) -> int:
    """Add two numbers."""
    print(">>> TOOL: add")
    return a + b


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


@weil_ai.agent(
    identity=os.environ["WEIL_IDENTITY"],
    auth_signer=get_signature,
    verify=False,
)
def create_math_agent():
    model = ChatOpenAI(
        model="gpt-5.1",
        temperature=0,
        api_key=os.environ["OPENAI_API_KEY"],
    )

    return weil_langchain.create_agent(
        model=model,
        tools=[add],
        pensieve=True,
        system_prompt="You are a math agent. Use tools for arithmetic always use your memory tools to save the information regarding asked and response.",
    )


if __name__ == "__main__":
    agent = create_math_agent()

    # This is optional when the agent was created through
    # weil_langchain.create_agent(...). It is useful as a fallback for already
    # created LangChain graphs.
    agent.setup_secure_langchain()

    result = agent.invoke(
        {
            "messages": [
                {
                    "role": "user",
                    "content": "what is my name",
                }
            ]
        }
    )
    print(result["messages"][-1].content)
