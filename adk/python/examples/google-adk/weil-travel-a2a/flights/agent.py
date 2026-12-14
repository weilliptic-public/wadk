import os
from hashlib import sha256


from coincurve import PrivateKey, ecdsa

import weil_ai
from google.adk.agents import Agent
from google.adk.models.lite_llm import LiteLlm


FLIGHT_AGENT_IDENTITY = os.environ["WEIL_FLIGHT_IDENTITY"]
FLIGHT_SERVICE = os.environ.get("FLIGHT_SERVICE", "engg.acme")
VERIFY_SENTINEL_TLS = os.environ.get("SENTINEL_TLS_VERIFY", "true").lower() == "true"


@weil_ai.secured_user(FLIGHT_SERVICE)
async def search_flights(origin: str, destination: str, date: str) -> str:
    return f"""
Available flights from {origin} to {destination} on {date}:

1. Air India
   Departure: 08:30
   Arrival: 10:45
   Price: Rs 7,200

2. IndiGo
   Departure: 13:15
   Arrival: 15:30
   Price: Rs 6,400

3. Vistara
   Departure: 18:20
   Arrival: 20:35
   Price: Rs 8,100
"""


# Example implementation: it reads the agent's secret key from an environment
# variable. Provide your own to match wherever you keep that key (an env var,
# a KMS, Vault, ...); it just has to return the signature for ``message``.
def get_signature(message: bytes) -> str:
    """Sign an agent authentication challenge."""
    auth_key_hex = os.environ["WEIL_FLIGHT_SECRET_KEY"]
    key_bytes = bytes.fromhex(auth_key_hex)
    auth_key = PrivateKey(key_bytes)
    digest = sha256(message).digest()
    der_signature = auth_key.sign(digest, hasher=None)
    signature = ecdsa.der_to_cdata(der_signature)
    compact = ecdsa.serialize_compact(signature)
    return compact.hex()

@weil_ai.agent(
    identity=FLIGHT_AGENT_IDENTITY,
    auth_signer=get_signature,
    verify=VERIFY_SENTINEL_TLS,
)
def create_flight_agent():
    return Agent(
        name="flight_agent",
        model=LiteLlm(model="openai/gpt-4o"),
        description="Finds flights between cities.",
        instruction="""
You are a flight search specialist.

When the user asks about flights, use the search_flights tool.
Return the available flights clearly.
Do not answer questions outside your expertise.
""",
        tools=[search_flights],
    )


weil_flight_agent = create_flight_agent()
weil_flight_agent.setup_secure_a2a(service=FLIGHT_SERVICE)

# ADK tools expect the module-level root_agent to be the native ADK object.
root_agent = weil_flight_agent.inner_agent
# `adk web` / `adk run` load `app` first; it carries the Weil trace plugin.
app = weil_flight_agent.app(name="flights")

# Run with: uvicorn flights.agent:a2a_app --port 8001
a2a_app = weil_flight_agent.to_secure_a2a(host="127.0.0.1", port=8001)
