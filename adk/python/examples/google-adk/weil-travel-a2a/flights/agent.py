import os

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


@weil_ai.agent(identity=FLIGHT_AGENT_IDENTITY, secret_key=os.environ["WEIL_FLIGHT_SECRET_KEY"], verify=VERIFY_SENTINEL_TLS)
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
