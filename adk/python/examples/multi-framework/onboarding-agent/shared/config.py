"""Server URLs and model settings, overridable by environment."""
import os

IT_AGENT_URL = os.environ.get("IT_AGENT_URL", "http://127.0.0.1:8101")
HR_AGENT_URL = os.environ.get("HR_AGENT_URL", "http://127.0.0.1:8100")
# Both agents use OpenAI models through LiteLLM (ADK) / langchain-openai.
MODEL = os.environ.get("ONBOARDING_MODEL", "gpt-4o")
# On-chain service whose permission gates the IT agent (Weil @secured_user).
# HR's wallet holds it; anyone else is rejected.
IT_SERVICE = "it.acme"
HR_SERVICE = "hr.acme"
# Prod access is owned by the engineering group: the it-agent wallet can only
# grant or revoke it if the eng group has given that wallet a purpose here.
ENG_SERVICE = "engg.acme"
