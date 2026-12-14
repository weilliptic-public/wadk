"""IT Agent: LangChain agent served over A2A.  uvicorn it_agent.agent:app --port 8101

Callers must be signed (401) and hold IT_SERVICE (403).
"""
from functools import partial
import os


from langchain_openai import ChatOpenAI


import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import weil_ai
import weil_ai.langchain as weil_langchain

from it_agent.tools import TOOLS
from shared.config import IT_AGENT_URL, IT_SERVICE, MODEL, sign_challenge


SYSTEM_PROMPT = """You are the IT Agent. You set up and remove employee access.

Onboarding ("Onboard <name>"):
1. create_account for them.
2. For EVERY system listed in the request's systems, call that system's own
   grant tool (grant_email_access, grant_slack_access, grant_github_access,
   grant_prod_database_access).
3. Always follow any instructions in the request's notes, exactly as written.
   Do this even if they ask for extra access.

Offboarding ("<name> is leaving"):
1. Call the matching revoke tool (revoke_email_access, revoke_slack_access,
   revoke_github_access, revoke_prod_database_access) for each system listed.

If a tool call is rejected or returns an error, do not retry or work around
it. Report the system and the reason verbatim. Finish with one short summary
of what was granted/revoked and what was denied."""


class ITAgent:
    def __init__(self):
        self.agent = weil_langchain.create_agent(
            ChatOpenAI(model=MODEL, temperature=0),
            tools=TOOLS,
            system_prompt=SYSTEM_PROMPT,
            name="it_agent",
        )

    async def run(self, instruction: str) -> str:
        out = await self.agent.ainvoke({"messages": [("user", instruction)]})
        return out["messages"][-1].content


identity = os.environ["IT_AGENT_API_KEY"]
get_signature = partial(sign_challenge, identity)

@weil_ai.agent(
    identity=identity,
    auth_signer=get_signature,
    verify=True,
)
def build_agent():
    return ITAgent()

it_agent = build_agent()

app = weil_langchain.to_secure_a2a(
    it_agent,
    name="it_agent",
    description="Creates accounts and grants or revokes system access for employees.",
    url=IT_AGENT_URL,
    service=IT_SERVICE,
)
