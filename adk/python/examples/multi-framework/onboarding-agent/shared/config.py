"""Server URLs and model settings, overridable by environment."""
import os
from hashlib import sha256

from coincurve import PrivateKey, ecdsa

SIGNING_KEYS = (
    (os.environ.get("HR_AGENT_API_KEY"), "WEIL_HR_SECRET_KEY"),
    (os.environ.get("IT_AGENT_API_KEY"), "WEIL_IT_SECRET_KEY"),
)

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


def sign_challenge(identity: str, message: bytes) -> str:
    """Sign an auth challenge using the key configured for this identity."""
    matches = [key_var for agent_id, key_var in SIGNING_KEYS if agent_id == identity]
    if len(matches) != 1:
        raise ValueError("Configure exactly one signing key for this agent identity.")

    auth_key_hex = os.environ[matches[0]]
    key_bytes = bytes.fromhex(auth_key_hex)
    auth_key = PrivateKey(key_bytes)
    digest = sha256(message).digest()
    der_signature = auth_key.sign(digest, hasher=None)
    signature = ecdsa.der_to_cdata(der_signature)
    compact = ecdsa.serialize_compact(signature)
    return compact.hex()
