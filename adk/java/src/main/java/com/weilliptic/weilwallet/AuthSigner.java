package com.weilliptic.weilwallet;

/**
 * Signs with an agent identity's auth key, wherever that key is kept: a key
 * management service, a vault, an HSM, or this process.
 *
 * <p>Sentinel asks for this signature twice: once to hand out the agent's
 * wallet ({@code /get_agent_wallet}), and on every transaction it signs for
 * the agent ({@code /sign_payload}). The SDK builds the exact bytes in both
 * cases; the signer only signs them, the same convention as the Python SDK's
 * {@code auth_signer}.</p>
 *
 * <pre>
 * WeilClient client = WeilClient.fromIdentity(
 *     "weil_...", message -&gt; myKeyService.signSha256(message));
 * </pre>
 *
 * <p>The key must be secp256k1, and its public key the one registered for the
 * identity (at creation, or through the rotate-auth-key command).</p>
 */
@FunctionalInterface
public interface AuthSigner {

    /**
     * Sign {@code message}: secp256k1 ECDSA over the SHA-256 digest of these
     * bytes.
     *
     * @param message the exact bytes to sign; hash them with SHA-256 first if
     *                the key service signs digests
     * @return the 64-byte compact signature {@code r || s} as 128 hex
     *         characters, without a recovery id or {@code 0x} prefix
     * @throws Exception if the key service could not sign
     */
    String sign(byte[] message) throws Exception;

    /**
     * A signer over an agent auth secret key held in this process, as hex:
     * the {@code WEIL_AGENT_SECRET_KEY} setup.
     *
     * @throws IllegalArgumentException if {@code secretKeyHex} is not 32 bytes of hex
     */
    static AuthSigner fromSecretKey(String secretKeyHex) {
        String hex = secretKeyHex == null ? "" : secretKeyHex.trim();
        if (!hex.matches("[0-9a-fA-F]{64}")) {
            throw new IllegalArgumentException(
                "invalid agent auth secret key: expected 32 bytes of hex");
        }
        Account account = Account.fromPrivateKeyAndAddress(PrivateKey.fromHex(hex), "");
        return account::sign;
    }
}
