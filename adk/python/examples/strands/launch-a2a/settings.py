"""Settings for the product-launch agents.

Each setting is taken from the environment variable of the same name when it
is set, and otherwise from the value written below. Do not commit real keys.
"""

import os
from hashlib import sha256

from coincurve import PrivateKey, ecdsa

from strands.models.openai import OpenAIModel


def _setting(name: str, value: str) -> str:
    return os.environ.get(name) or value


# Each agent's Weil identity (its Agent Registry API key, "weil_...").
WEIL_DIRECTOR_IDENTITY = _setting("WEIL_DIRECTOR_IDENTITY", "")
WEIL_COMPLIANCE_IDENTITY = _setting("WEIL_COMPLIANCE_IDENTITY", "")
WEIL_RESEARCH_IDENTITY = _setting("WEIL_RESEARCH_IDENTITY", "")
WEIL_MEDIA_IDENTITY = _setting("WEIL_MEDIA_IDENTITY", "")
SIGNING_KEYS = (
    (WEIL_DIRECTOR_IDENTITY, "WEIL_DIRECTOR_SECRET_KEY"),
    (WEIL_COMPLIANCE_IDENTITY, "WEIL_COMPLIANCE_SECRET_KEY"),
    (WEIL_RESEARCH_IDENTITY, "WEIL_RESEARCH_SECRET_KEY"),
    (WEIL_MEDIA_IDENTITY, "WEIL_MEDIA_SECRET_KEY"),
)

# The service the servers gate callers on, and the @secured tools check.
WEIL_SERVICE = _setting("WEIL_SERVICE", "engg.acme")

# The Sentinel every agent talks to. Set VERIFY_SENTINEL_TLS=false for local self-signed certificates.
SENTINEL_HOST = _setting("SENTINEL_HOST", "https://sentinel.weilliptic.ai")
VERIFY_SENTINEL_TLS = os.environ.get("VERIFY_SENTINEL_TLS", "true").lower() != "false"

OPENAI_API_KEY = _setting("OPENAI_API_KEY", "")
OPENAI_MODEL = _setting("OPENAI_MODEL", "gpt-5")

# Where the director finds the two servers.
RESEARCH_URL = _setting("RESEARCH_URL", "http://127.0.0.1:8211")
MEDIA_URL = _setting("MEDIA_URL", "http://127.0.0.1:8212")


def required(name: str) -> str:
    """The setting *name*, or a clear error when it is set nowhere."""
    value = globals()[name]
    if not value:
        raise RuntimeError(f"{name} is not set: export it, put it in .env, or write it in settings.py")
    return value


def openai_model() -> OpenAIModel:
    # GPT-5 and the o-series reject "max_tokens"; this one covers their
    # hidden reasoning too, so keep it generous.
    return OpenAIModel(
        client_args={"api_key": required("OPENAI_API_KEY")},
        model_id=OPENAI_MODEL,
        params={"max_completion_tokens": 8000},
    )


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
