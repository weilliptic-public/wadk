package com.weilliptic.weilwallet;

import com.fasterxml.jackson.core.JsonProcessingException;
import com.fasterxml.jackson.core.type.TypeReference;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import com.fasterxml.jackson.databind.SerializationFeature;
import com.weilliptic.weilwallet.api.*;
import com.weilliptic.weilwallet.transaction.OrgContext;
import com.weilliptic.weilwallet.transaction.TransactionHeader;
import com.weilliptic.weilwallet.transaction.TransactionResult;

import java.io.IOException;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.charset.StandardCharsets;
import java.time.Duration;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.TreeMap;
import java.util.UUID;
import java.util.concurrent.Semaphore;
import java.util.concurrent.locks.ReentrantLock;

/**
 * High-level client for WeilChain applet methods. Holds an HTTP client, a signer Wallet, and a concurrency limiter.
 */
public class WeilClient implements AutoCloseable {

    private static final ObjectMapper JSON = new ObjectMapper();
    /** Compact JSON with object keys sorted at every level: what Sentinel rebuilds and hashes. */
    private static final ObjectMapper CANONICAL_JSON =
        new ObjectMapper().configure(SerializationFeature.ORDER_MAP_ENTRIES_BY_KEYS, true);
    /** Domain tags Sentinel checks, so a signature for one request cannot be used for the other. */
    private static final byte[] GET_ID_TAG = "WEIL-GETID-V1".getBytes(StandardCharsets.UTF_8);
    private static final byte[] REMOTE_SIGN_TAG = "REMOTE_SIGN:".getBytes(StandardCharsets.UTF_8);
    private static final String AUDIT_APPLET_SVC_NAME = "auditor::weil";

    /** WeilStream's publisher applet, as the Python SDK's client addresses it. */
    public static final String PUBLISHER_APPLET_SVC_NAME = "publisher::weil";

    /** Applet addresses resolved by service name, pinned to this wallet's pod. */
    private final Map<String, ContractId> appletIds = new java.util.concurrent.ConcurrentHashMap<>();

    private final Wallet wallet;
    private final String sentinelHost;
    private final HttpClient httpClient;
    private final Semaphore semaphore;
    private final ReentrantLock walletLock = new ReentrantLock();
    private volatile ContractId auditContractId;
    private boolean remoteSigning;
    /** Set for an agent identity client: the identity and the signer for its auth key. */
    private String agentId;
    private AuthSigner authSigner;

    /**
     * Create a WeilClient by loading a wallet directly from a wallet.wc file.
     *
     * @param path Path to the wallet.wc file.
     * @return A new WeilClient bound to the loaded wallet.
     * @throws IOException If the file cannot be read or parsed.
     */
    public static WeilClient fromWalletFile(String path) throws IOException {
        return new WeilClient(Wallet.fromWalletFile(path));
    }

    /**
     * Create a WeilClient from an Agent Registry identity, signing with the
     * agent auth key wherever it is kept.
     *
     * <p>{@code authSigner} signs a challenge Sentinel issues for this
     * identity, which Sentinel checks before it hands out the wallet, and then
     * a fresh request for every transaction Sentinel signs for the agent
     * ({@code /sign_payload}). The returned wallet is public-only: no wallet
     * key is held here, and nothing kept in this process can make Sentinel
     * sign without the auth key.</p>
     */
    public static WeilClient fromIdentity(String identity, AuthSigner authSigner)
        throws IOException, InterruptedException {
        return fromIdentity(identity, authSigner, null);
    }

    public static WeilClient fromIdentity(String identity, AuthSigner authSigner, String sentinelHost)
        throws IOException, InterruptedException {
        if (identity == null || identity.isBlank()) {
            throw new IllegalArgumentException("identity must be a non-empty string");
        }
        if (authSigner == null) {
            throw new IllegalArgumentException("authSigner is required with an identity");
        }
        String host = sentinelHost != null && !sentinelHost.isEmpty() ? sentinelHost : Constants.SENTINEL_HOST;
        HttpClient httpClient = TlsMode.httpClient();
        JsonNode walletJson = getAgentWalletJson(httpClient, host, identity, authSigner);
        Wallet wallet = Wallet.fromWalletJson(walletJson, true);
        // The connection the wallet was fetched on is kept for the client's
        // calls, so the first of them needs no second TLS handshake.
        WeilClient client = new WeilClient(wallet, null, host, httpClient);
        client.remoteSigning = true;
        client.agentId = identity;
        client.authSigner = authSigner;
        return client;
    }

    /**
     * {@link #fromIdentity(String, AuthSigner)} with the agent auth secret key
     * held in this process, as hex ({@code WEIL_AGENT_SECRET_KEY}).
     */
    public static WeilClient fromIdentity(String identity, String secretKey)
        throws IOException, InterruptedException {
        return fromIdentity(identity, AuthSigner.fromSecretKey(secretKey), null);
    }

    public static WeilClient fromIdentity(String identity, String secretKey, String sentinelHost)
        throws IOException, InterruptedException {
        return fromIdentity(identity, AuthSigner.fromSecretKey(secretKey), sentinelHost);
    }

    public WeilClient(Wallet wallet) {
        this(wallet, null, null);
    }

    public WeilClient(Wallet wallet, String sentinelHost) {
        this(wallet, null, sentinelHost);
    }

    public WeilClient(Wallet wallet, Integer concurrency, String sentinelHost) {
        this(wallet, concurrency, sentinelHost, TlsMode.httpClient());
    }

    private WeilClient(Wallet wallet, Integer concurrency, String sentinelHost, HttpClient httpClient) {
        this.wallet = wallet;
        this.sentinelHost = sentinelHost != null && !sentinelHost.isEmpty() ? sentinelHost : Constants.SENTINEL_HOST;
        this.httpClient = httpClient;
        int conc = concurrency != null ? concurrency : Constants.DEFAULT_CONCURRENCY;
        this.semaphore = new Semaphore(conc);
        this.auditContractId = null;
        this.remoteSigning = false;
        this.agentId = null;
        this.authSigner = null;
    }

    /**
     * Fetch the wallet JSON for an agent identity from Sentinel: a fresh
     * challenge for the identity, signed with the agent auth key, then
     * {@code { identity, challenge, signature, remote_sign }} to
     * {@code /get_agent_wallet}.
     */
    private static JsonNode getAgentWalletJson(
        HttpClient httpClient,
        String sentinelHost,
        String identity,
        AuthSigner authSigner
    ) throws IOException, InterruptedException {
        String challenge = getAgentWalletChallenge(httpClient, sentinelHost, identity);
        Map<String, Object> payload = new LinkedHashMap<>();
        payload.put("identity", identity);
        payload.put("challenge", challenge);
        payload.put("signature", signWith(authSigner, authMessage(identity, challenge)));
        // Sentinel signs for this client, so it asks for the masked wallet, as
        // the Python, Go and Rust SDKs do.
        payload.put("remote_sign", true);

        String url = sentinelHost.replaceAll("/$", "") + "/get_agent_wallet";
        String body = JSON.writeValueAsString(payload);
        HttpRequest request = HttpRequest.newBuilder()
            .uri(URI.create(url))
            .timeout(Duration.ofSeconds(60))
            .header("Content-Type", "application/json")
            .POST(HttpRequest.BodyPublishers.ofString(body, StandardCharsets.UTF_8))
            .build();

        HttpResponse<String> response = httpClient.send(request, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
        // Sentinel reports some failures as plain text rather than JSON, so the
        // body is only parsed once it is known to be a success, and an error
        // keeps its own wording instead of surfacing as a JSON parse error.
        if (response.statusCode() < 200 || response.statusCode() >= 300) {
            String message = response.body();
            try {
                JsonNode error = JSON.readTree(message);
                if (error.has("message")) {
                    message = error.get("message").asText();
                }
            } catch (IOException notJson) {
                // keep the raw body
            }
            throw new RuntimeException("agent wallet lookup failed: HTTP " + response.statusCode() + ": " + message);
        }
        JsonNode result;
        try {
            result = JSON.readTree(response.body());
        } catch (IOException notJson) {
            throw new RuntimeException("agent wallet lookup failed: HTTP " + response.statusCode()
                + ": " + response.body(), notJson);
        }

        if (result.isObject() && "wallet".equals(result.path("type").asText())) {
            return result;
        }
        if (result.isTextual()) {
            return JSON.readTree(result.asText());
        }
        throw new RuntimeException("agent wallet lookup failed: unexpected response type");
    }

    /**
     * A fresh, short-lived challenge bound to {@code identity}, from
     * {@code /get_agent_wallet_challenge}: signed before the wallet lookup, so
     * a signature seen once cannot be replayed.
     */
    private static String getAgentWalletChallenge(
        HttpClient httpClient, String sentinelHost, String identity)
        throws IOException, InterruptedException {
        String url = sentinelHost.replaceAll("/$", "") + "/get_agent_wallet_challenge";
        HttpRequest request = HttpRequest.newBuilder()
            .uri(URI.create(url))
            .timeout(Duration.ofSeconds(60))
            .header("Content-Type", "application/json")
            .POST(HttpRequest.BodyPublishers.ofString(
                JSON.writeValueAsString(Map.of("identity", identity)), StandardCharsets.UTF_8))
            .build();
        HttpResponse<String> response;
        try {
            response = httpClient.send(request, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
        } catch (IOException e) {
            throw new IOException("agent wallet challenge request failed: "
                + (e.getMessage() != null ? e.getMessage() : e.toString()), e);
        }
        JsonNode result;
        try {
            result = JSON.readTree(response.body());
        } catch (IOException notJson) {
            throw new RuntimeException("agent wallet challenge failed: " + response.body().trim(), notJson);
        }
        if (response.statusCode() < 200 || response.statusCode() >= 300) {
            throw new RuntimeException(
                "agent wallet challenge failed: HTTP " + response.statusCode() + " " + result);
        }
        JsonNode challenge = result.get("challenge");
        if (challenge == null || !challenge.isTextual()) {
            throw new RuntimeException("agent wallet challenge response missing challenge");
        }
        return challenge.asText();
    }

    /**
     * The bytes signed for a wallet lookup:
     * {@code WEIL-GETID-V1 || identity || challenge}, each field
     * length-prefixed ({@link #encodeFields}), so the signature cannot be
     * replayed for another identity or another protocol.
     */
    static byte[] authMessage(String identity, String challenge) {
        return encodeFields(
            GET_ID_TAG,
            identity.getBytes(StandardCharsets.UTF_8),
            challenge.getBytes(StandardCharsets.UTF_8));
    }

    /**
     * The bytes signed for a {@code /sign_payload} request:
     * {@code REMOTE_SIGN: || identity || timestamp (8-byte big-endian ms) ||
     * SHA-256(payload JSON)}, exactly as Sentinel rebuilds them.
     */
    static byte[] remoteSignMessage(String identity, long timestampMillis, String payloadJson) {
        byte[] id = identity.getBytes(StandardCharsets.UTF_8);
        byte[] digest = Utils.hashSha256(payloadJson.getBytes(StandardCharsets.UTF_8));
        return java.nio.ByteBuffer.allocate(REMOTE_SIGN_TAG.length + id.length + Long.BYTES + digest.length)
            .put(REMOTE_SIGN_TAG)
            .put(id)
            .putLong(timestampMillis)
            .put(digest)
            .array();
    }

    /**
     * Ask {@code signer} for its signature over {@code message} and check its
     * shape, so a signer returning the wrong format fails here, naming the
     * signer, rather than as a bare rejection from Sentinel.
     */
    static String signWith(AuthSigner signer, byte[] message) throws IOException {
        String signature;
        try {
            signature = signer.sign(message);
        } catch (Exception e) {
            if (e instanceof InterruptedException) {
                Thread.currentThread().interrupt();
            }
            throw new IOException("auth signer failed: " + describe(e), e);
        }
        String hex = signature == null ? "" : signature.trim();
        if (!hex.matches("[0-9a-fA-F]{128}")) {
            throw new IOException("auth signer returned an invalid signature: expected the 64-byte"
                + " compact secp256k1 signature (r || s) as 128 hex characters");
        }
        return hex;
    }

    private static String describe(Exception e) {
        return e.getMessage() != null ? e.getMessage() : e.getClass().getSimpleName();
    }

    /** Each field as a 4-byte big-endian length and its bytes, as Sentinel encodes them. */
    static byte[] encodeFields(byte[]... fields) {
        int total = 0;
        for (byte[] field : fields) {
            total += 4 + field.length;
        }
        java.nio.ByteBuffer encoded = java.nio.ByteBuffer.allocate(total);
        for (byte[] field : fields) {
            encoded.putInt(field.length).put(field);
        }
        return encoded.array();
    }

    public static boolean walletHasExecutionPermission(String walletAddr, String svcName)
        throws IOException, InterruptedException {
        return walletHasExecutionPermission(walletAddr, svcName, Constants.SENTINEL_HOST);
    }

    /**
     * Whether {@code walletAddr} satisfies the secured rule {@code svcName}
     * with Execution keys. {@code svcName} is one scope ({@code "engg.weil"})
     * or a rule over several; see {@link SecuredRule}.
     */
    public static boolean walletHasExecutionPermission(String walletAddr, String svcName, String sentinelHost)
        throws IOException, InterruptedException {
        return grantingPurpose(walletAddr, svcName, List.of("Execution"), sentinelHost) != null;
    }

    public static boolean walletHasManagementPermission(String walletAddr, String svcName)
        throws IOException, InterruptedException {
        return walletHasManagementPermission(walletAddr, svcName, Constants.SENTINEL_HOST);
    }

    /**
     * Whether {@code walletAddr} satisfies the secured rule {@code svcName}
     * with Management keys. {@code svcName} is one scope or a rule over
     * several; see {@link SecuredRule}.
     */
    public static boolean walletHasManagementPermission(String walletAddr, String svcName, String sentinelHost)
        throws IOException, InterruptedException {
        return grantingPurpose(walletAddr, svcName, List.of("Management"), sentinelHost) != null;
    }

    /**
     * Thrown when a secured rule's outcome could not be decided: a check the
     * rule depended on failed (identity applet missing, a
     * {@code key_has_purpose} call errored) and the rest of the rule could not
     * decide without it. Callers treat it as "could not check", never as a grant.
     */
    public static final class SecuredCheckException extends IOException {
        private final String rule;
        private final List<String> failures;

        public SecuredCheckException(String rule, List<String> failures) {
            super("secured check for '" + rule + "' could not be completed: "
                + (failures.isEmpty() ? "unknown failure" : String.join("; ", failures)));
            this.rule = rule;
            this.failures = List.copyOf(failures);
        }

        public String rule() {
            return rule;
        }

        public List<String> failures() {
            return failures;
        }
    }

    /** Asks whether {@code key} holds {@code purpose} on {@code org}'s identity applet. */
    @FunctionalInterface
    interface PurposeProbe {
        boolean keyHasPurpose(String org, String key, String purpose) throws Exception;
    }

    /**
     * The purpose that grants {@code walletAddr} access under the secured rule
     * {@code rule}, or null when it is refused.
     *
     * <p>{@code rule} is one scope ({@code "engg.weil"}, or {@code "weil"} for
     * org-level) or a boolean rule over several, such as
     * {@code "infrastructure.weil & !finance.weil"} — see {@link SecuredRule}.
     * It is evaluated "root access first", like the Rust macros: the caller's
     * org-level key (the bare address) is checked once for every org the rule
     * names, then each {@code "subgroup.org"} condition passes on that
     * org-level key or on {@code "<subgroup>_<address>"}. Each org's identity
     * applet, {@code "identity::<org>"}, is resolved once per call.</p>
     *
     * <p>Each key is asked for {@code purposes} in the order given; the purpose
     * returned is the first one that matched while evaluating the rule. A rule
     * satisfied without any key matching (only {@code !} conditions) reports
     * the first purpose listed.</p>
     *
     * @throws SecuredRule.ParseException {@code rule} is malformed
     * @throws SecuredCheckException a check the rule depended on failed, so
     *     the outcome is unknown; a failure on a branch the rule did not need
     *     does not throw
     */
    public static String grantingPurpose(
        String walletAddr, String rule, List<String> purposes, String sentinelHost)
        throws IOException, InterruptedException {
        SecuredRule.Expr expr = SecuredRule.parse(rule);
        String host = sentinelHost != null && !sentinelHost.isEmpty() ? sentinelHost : Constants.SENTINEL_HOST;
        HttpClient httpClient = TlsMode.httpClient();

        // The identity applet is looked up by name alone: it belongs to the
        // organisation, not to the wallet being asked about. One lookup per
        // org, its failure remembered too.
        Map<String, Object> applets = new LinkedHashMap<>();
        PurposeProbe probe = (org, key, purpose) -> {
            if (!applets.containsKey(org)) {
                try {
                    applets.put(org, getAppletIdForName(httpClient, host, "identity::" + org, null));
                } catch (Exception e) {
                    applets.put(org, e);
                }
            }
            Object applet = applets.get(org);
            if (applet instanceof Exception e) {
                throw new IOException("identity::" + org + " did not resolve: " + e.getMessage(), e);
            }
            return keyHasPurpose(httpClient, host, (ContractId) applet, walletAddr, key, purpose);
        };
        String granted = grantingPurpose(walletAddr, rule, expr, purposes, probe);
        if (Thread.currentThread().isInterrupted()) {
            throw new InterruptedException("secured check interrupted");
        }
        return granted;
    }

    /** {@link #grantingPurpose(String, String, List, String)} over any probe; for tests. */
    static String grantingPurpose(
        String walletAddr, String rule, SecuredRule.Expr expr, List<String> purposes, PurposeProbe probe)
        throws SecuredCheckException {
        List<String> matched = new java.util.ArrayList<>();
        java.util.Set<String> failures = new java.util.LinkedHashSet<>();

        SecuredRule.KeyCheck checkKey = (org, key) -> {
            boolean unknown = false;
            for (String purpose : purposes) {
                try {
                    if (probe.keyHasPurpose(org, key, purpose)) {
                        matched.add(purpose);
                        return Boolean.TRUE;
                    }
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                    failures.add("interrupted asking " + key + " for " + purpose + " on " + org);
                    unknown = true;
                } catch (Exception e) {
                    failures.add(String.valueOf(e.getMessage()).startsWith("identity::")
                        ? e.getMessage()
                        : "key_has_purpose(" + key + ", " + purpose + ") on " + org + " failed: " + e.getMessage());
                    unknown = true;
                }
            }
            return unknown ? null : Boolean.FALSE;
        };

        Boolean outcome = SecuredRule.evaluateRootFirst(expr, checkKey, walletAddr);
        if (Boolean.TRUE.equals(outcome)) {
            if (!matched.isEmpty()) {
                return matched.get(0);
            }
            return purposes.isEmpty() ? null : purposes.get(0);
        }
        if (outcome == null) {
            throw new SecuredCheckException(rule, List.copyOf(failures));
        }
        return null;
    }

    private static boolean keyHasPurpose(
        HttpClient httpClient, String host, ContractId appletId,
        String walletAddr, String key, String purpose)
        throws IOException, InterruptedException {
        String methodArgs = JSON.writeValueAsString(Map.of(
            "key", key,
            "purpose", purpose
        ));

        TransactionHeader header = new TransactionHeader(
            Utils.currentTimeMillis(),
            "",
            walletAddr,
            walletAddr,
            // An empty string, not null: this query carries no signature, and
            // the node's header field is a string. A JSON null is not the same
            // value, and the submit never comes back.
            "",
            appletId.podCounter(),
            0,
            UUID.randomUUID().toString(),
            null
        );
        TransactionPayload txn = new TransactionPayload(
            false,
            header,
            new Verifier(),
            new UserTransaction("SmartContractExecutor", appletId, "key_has_purpose", methodArgs, true)
        );
        TransactionResult resp = PlatformApi.submitTransaction(
            new SubmitTxnRequest(txn),
            httpClient,
            host,
            false
        );
        JsonNode result = JSON.readTree(resp.getTxnResult());
        if (!result.has("Ok")) {
            return false;
        }
        JsonNode ok = result.get("Ok");
        if (ok.isBoolean()) {
            return ok.asBoolean();
        }
        if (ok.isTextual()) {
            return "true".equals(ok.asText());
        }
        return false;
    }

    public static String queryApplet(
        String sentinelHost, ContractId appletId, String method, String argsJson)
        throws IOException, InterruptedException {
        String host = sentinelHost != null ? sentinelHost : Constants.SENTINEL_HOST;
        TransactionHeader header = new TransactionHeader(
            Utils.currentTimeMillis(),
            "",
            "",
            "",
            "",
            appletId.podCounter(),
            0,
            UUID.randomUUID().toString(),
            null
        );
        TransactionPayload txn = new TransactionPayload(
            false,
            header,
            new Verifier(),
            new UserTransaction("SmartContractExecutor", appletId, method, argsJson, true)
        );
        TransactionResult resp = PlatformApi.submitTransaction(
            new SubmitTxnRequest(txn),
            TlsMode.httpClient(),
            host,
            false
        );
        return resp.getTxnResult();
    }

    /**
     * Resolve a service name (e.g. {@code "identity::weil"}) to its ContractId.
     *
     * <p>Exposed for the ADK integration, which addresses applets by name.</p>
     */
    public static ContractId resolveApplet(String svcName, String sentinelHost, String walletAddr)
        throws IOException, InterruptedException {
        String host = sentinelHost != null ? sentinelHost : Constants.SENTINEL_HOST;
        HttpClient httpClient = TlsMode.httpClient();
        return getAppletIdForName(httpClient, host, svcName, walletAddr);
    }

    private static ContractId getAppletIdForName(
        HttpClient httpClient,
        String sentinelHost,
        String svcName,
        String walletAddress
    ) throws IOException, InterruptedException {
        Map<String, String> payload = walletAddress != null && !walletAddress.isEmpty()
            ? Map.of("svc_name", svcName, "wallet_address", walletAddress)
            : Map.of("svc_name", svcName);
        String body = JSON.writeValueAsString(payload);
        HttpRequest request = HttpRequest.newBuilder()
            .uri(URI.create(sentinelHost.replaceAll("/$", "") + "/get_applet_address"))
            .timeout(Duration.ofSeconds(60))
            .header("Content-Type", "application/json")
            .POST(HttpRequest.BodyPublishers.ofString(body, StandardCharsets.UTF_8))
            .build();
        HttpResponse<String> response = httpClient.send(request, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
        if (response.statusCode() < 200 || response.statusCode() >= 300) {
            throw new RuntimeException("get_applet_address failed: HTTP " + response.statusCode() + " " + response.body());
        }
        Map<String, Object> data = JSON.readValue(response.body(), new TypeReference<Map<String, Object>>() {});
        if (data.containsKey("Ok")) {
            Object ok = data.get("Ok");
            String address = ok != null ? ok.toString() : null;
            if (address != null && !address.isEmpty()) {
                return ContractId.of(address);
            }
        }
        throw new RuntimeException("get_applet_address failed: " + data.getOrDefault("Err", data));
    }

    public Map<String, String> buildAuthHeaders() {
        return buildAuthHeaders(null);
    }

    /**
     * Build signed auth headers, optionally bound to a request body.
     *
     * <p>Signs locally, or through Sentinel for API-key wallets that hold no
     * private key. Either way the headers carry two addresses: the 64-hex
     * {@code sha256(public key)} in {@code X-Wallet-Address}, which a server
     * can re-derive from the signature to prove key ownership, and the
     * canonical sentinel-minted address inside the signed message, which is
     * what identity applets are keyed on and cannot be derived from a key.
     * See {@link WeilAuth#canonicalAddress}.</p>
     *
     * @param body request body to bind, or null for no binding
     */
    public Map<String, String> buildAuthHeaders(Object body) {
        if (!remoteSigning) {
            walletLock.lock();
            try {
                return WeilAuth.buildHeaders(wallet, body);
            } finally {
                walletLock.unlock();
            }
        }
        try {
            String timestamp = String.valueOf(System.currentTimeMillis() / 1000L);
            Map<String, String> message = new TreeMap<>();
            message.put("timestamp", timestamp);
            String canonical;
            byte[] publicKey;
            walletLock.lock();
            try {
                canonical = wallet.getAddress();
                publicKey = wallet.getPublicKeyUncompressed();
            } finally {
                walletLock.unlock();
            }
            message.put("address", canonical);
            String bodyHash = null;
            String nonce = null;
            if (body != null) {
                bodyHash = WeilAuth.bodySha256(body);
                nonce = Utils.bytesToHex(randomBytes(16));
                message.put("body_sha256", bodyHash);
                message.put("nonce", nonce);
            }
            String json = JSON.writeValueAsString(message);
            Map<String, Object> payload =
                JSON.readValue(json, new TypeReference<Map<String, Object>>() {});
            String signature = signMessage(payload);

            Map<String, String> headers = new TreeMap<>();
            headers.put("X-Wallet-Address", Utils.bytesToHex(Utils.hashSha256(publicKey)));
            headers.put("X-Signature", signature);
            headers.put("X-Message", json);
            headers.put("X-Timestamp", timestamp);
            if (bodyHash != null) {
                headers.put("X-Body-SHA256", bodyHash);
                headers.put("X-Nonce", nonce);
            }
            return headers;
        } catch (Exception e) {
            throw new RuntimeException("failed to build Weil auth headers", e);
        }
    }

    private static byte[] randomBytes(int count) {
        byte[] bytes = new byte[count];
        new java.security.SecureRandom().nextBytes(bytes);
        return bytes;
    }

    public String walletAddress() {
        walletLock.lock();
        try {
            return wallet.getAddress();
        } finally {
            walletLock.unlock();
        }
    }

    /**
     * Resolve and cache the audit applet contract address from the Sentinel API.
     *
     * <p>Sends the caller's own {@code wallet_address} alongside {@code svc_name} so Sentinel pins
     * resolution to that wallet's home weilpod (derived server-side from the pod counter embedded
     * in the address) instead of falling back to a random pod in its region. Without this,
     * {@code validate_and_persist_receipt} can land on a pod whose local {@code identity::<org>}
     * copy never saw this wallet's membership.</p>
     */
    private synchronized ContractId getAuditContractId() throws IOException, InterruptedException {
        if (auditContractId != null) {
            return auditContractId;
        }
        String walletAddress;
        walletLock.lock();
        try {
            walletAddress = wallet.getAddress();
        } finally {
            walletLock.unlock();
        }
        String url = sentinelHost.replaceAll("/$", "") + "/get_applet_address";
        String body = JSON.writeValueAsString(
            Map.of("svc_name", AUDIT_APPLET_SVC_NAME, "wallet_address", walletAddress));
        HttpRequest request = HttpRequest.newBuilder()
            .uri(URI.create(url))
            .timeout(Duration.ofSeconds(30))
            .header("Content-Type", "application/json")
            .POST(HttpRequest.BodyPublishers.ofString(body, StandardCharsets.UTF_8))
            .build();
        HttpResponse<String> response = httpClient.send(request, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
        if (response.statusCode() < 200 || response.statusCode() >= 300) {
            throw new RuntimeException("get_applet_address failed: HTTP " + response.statusCode() + " " + response.body());
        }
        Map<String, Object> data = JSON.readValue(response.body(), new TypeReference<Map<String, Object>>() {});
        if (data.containsKey("Ok")) {
            Object ok = data.get("Ok");
            String address = ok != null ? ok.toString() : null;
            if (address != null && !address.isEmpty()) {
                auditContractId = ContractId.of(address);
                return auditContractId;
            }
        }
        throw new RuntimeException("get_applet_address failed: " + data.getOrDefault("Err", data));
    }

    /**
     * Execute the audit contract method and return the transaction result.
     */
    public TransactionResult audit(String log) throws IOException, InterruptedException {
        ContractId contractId = getAuditContractId();
        return execute(contractId, "audit", auditArgs(log), false);
    }

    // ── WeilStream ───────────────────────────────────────────────────────────

    /**
     * Create a WeilStream topic through {@code publisher::weil}, signed by this
     * wallet, which becomes the topic's publisher of record.
     *
     * <p>Mirrors the Python SDK's {@code WeilClient.create_topic}. Waits for the
     * applet to run.</p>
     */
    public TransactionResult createTopic(String topic, String description, long retentionInBytes)
        throws IOException, InterruptedException {
        Map<String, Object> args = new LinkedHashMap<>();
        args.put("topic", topic);
        args.put("description", description);
        args.put("retention_in_bytes", retentionInBytes);
        return execute(appletId(PUBLISHER_APPLET_SVC_NAME), "create_topic",
            JSON.writeValueAsString(args), false, false);
    }

    /**
     * Publish {@code payload} to {@code topic} through {@code publisher::weil},
     * signed by this wallet. Waits for the applet to run.
     *
     * <p>Mirrors the Python SDK's {@code WeilClient.publish}.</p>
     */
    public TransactionResult publish(String topic, String payload)
        throws IOException, InterruptedException {
        return publish(PUBLISHER_APPLET_SVC_NAME, topic, payload, false);
    }

    /**
     * Publish through the publisher applet named {@code publisherSvcName}, such
     * as an organisation's own {@code publisher::<org>}.
     *
     * @param isNonBlocking true to return once submitted, without waiting for
     *                      the applet to run
     */
    public TransactionResult publish(
        String publisherSvcName, String topic, String payload, boolean isNonBlocking)
        throws IOException, InterruptedException {
        Map<String, Object> args = new LinkedHashMap<>();
        args.put("topic", topic);
        args.put("payload", payload);
        return execute(appletId(publisherSvcName), "publish",
            JSON.writeValueAsString(args), false, isNonBlocking);
    }

    /**
     * An applet's address by service name, resolved once and cached. Sends
     * this wallet's address, so Sentinel answers from the wallet's home pod.
     */
    public ContractId appletId(String svcName) throws IOException, InterruptedException {
        ContractId cached = appletIds.get(svcName);
        if (cached != null) {
            return cached;
        }
        ContractId resolved = getAppletIdForName(httpClient, sentinelHost, svcName, walletAddress());
        appletIds.put(svcName, resolved);
        return resolved;
    }

    // ── Auditor receipts ─────────────────────────────────────────────────────

    /** Where {@link #persistReceipt} stored a receipt. */
    public record ReceiptRef(long location, String receiptId) {
        /** The storage cloud, from the high 16 bits of {@code location}. */
        public int cloud() {
            return (int) ((location >>> 16) & 0xFFFF);
        }

        /** The bucket, from the low 16 bits of {@code location}. */
        public int bucket() {
            return (int) (location & 0xFFFF);
        }
    }

    /**
     * Store {@code content} as a receipt through the auditor's
     * {@code validate_and_persist_receipt}, which checks this wallet's org
     * membership and keys the receipt by the SHA-256 of the content.
     *
     * <p>Mirrors the Go SDK's {@code PersistReceipt}. Waits for the applet.</p>
     */
    public ReceiptRef persistReceipt(String content) throws IOException, InterruptedException {
        OrgInfo org = org();
        Map<String, Object> args = new LinkedHashMap<>();
        args.put("org", org != null ? org.name() : null);
        args.put("subgroup", org != null ? org.subgroup() : null);
        args.put("hash", Utils.bytesToHex(Utils.hashSha256(content.getBytes(StandardCharsets.UTF_8))));
        args.put("content", content);
        TransactionResult result = execute(getAuditContractId(), "validate_and_persist_receipt",
            JSON.writeValueAsString(args), false, false);
        JsonNode ok = unwrapResult(result.getTxnResult(), "validate_and_persist_receipt");
        if (ok == null || !ok.isObject()) {
            throw new RuntimeException("validate_and_persist_receipt returned no receipt: "
                + result.getTxnResult());
        }
        return new ReceiptRef(ok.path("location").asLong(), ok.path("receipt_id").asText(null));
    }

    /**
     * An applet result with its envelope taken off, as the Python SDK does it:
     * {@code {"Ok": ...}} unwrapped, then, when the value is a string, parsed
     * once more, since the platform re-serializes a callee's return value to
     * JSON text. A string that is not JSON is returned as is.
     *
     * @throws RuntimeException on {@code {"Err": ...}}
     */
    public static JsonNode unwrapResult(String txnResult, String method) {
        if (txnResult == null || txnResult.isEmpty()) {
            return null;
        }
        JsonNode node;
        try {
            node = JSON.readTree(txnResult);
        } catch (IOException e) {
            throw new RuntimeException("failed to parse " + method + " response: " + txnResult, e);
        }
        if (node != null && node.isObject()) {
            if (node.has("Err")) {
                throw new RuntimeException(method + " returned an error: " + node.get("Err"));
            }
            if (node.has("Ok")) {
                node = node.get("Ok");
            }
        }
        if (node != null && node.isTextual()) {
            try {
                return JSON.readTree(node.asText());
            } catch (IOException notJson) {
                return node;
            }
        }
        return node;
    }

    /** The active organisation membership, or null when the wallet has none. */
    public OrgInfo org() {
        walletLock.lock();
        try {
            return wallet.org();
        } finally {
            walletLock.unlock();
        }
    }

    /**
     * The auditor applet's arguments: the entry plus the organisation it was
     * written under.
     *
     * <p>{@code org} and {@code subgroup} are passed as method arguments, not
     * just carried in the signed header, so the applet can attribute the entry
     * without re-deriving it. Both are always present, null when the wallet has
     * no active org.</p>
     */
    public String auditArgs(String log) throws IOException {
        OrgInfo org = org();
        Map<String, Object> args = new LinkedHashMap<>();
        args.put("log", log != null ? log : "");
        args.put("org", org != null ? org.name() : null);
        args.put("subgroup", org != null ? org.subgroup() : null);
        return JSON.writeValueAsString(args);
    }

    // ── Multi-account management ──────────────────────────────────────────

    /**
     * Switch the active account in the wallet.
     *
     * <p>Thread-safe: acquires the wallet lock before mutating the wallet.</p>
     *
     * <p>Also drops the cached audit contract id — it's pinned to whichever account's home pod
     * resolved it (see {@link #getAuditContractId()}), so a stale entry from the previous account
     * must not leak into calls made under the new one. The wallet lock is released before the
     * monitor guarding the cache is taken, because {@code getAuditContractId} holds them in the
     * opposite order and holding both here would risk a deadlock.</p>
     *
     * @param selected The account selector (e.g. {@code SelectedAccount.External(1)}).
     */
    public void setAccount(SelectedAccount selected) {
        walletLock.lock();
        try {
            wallet.setIndex(selected);
        } finally {
            walletLock.unlock();
        }
        synchronized (this) {
            auditContractId = null;
        }
    }

    /**
     * Read back the receipt content currently persisted for {@code commitHash}, or an empty
     * {@link Optional} if nothing has been persisted for it yet.
     *
     * <p>Used by the same-turn-commit-gap amend path to fetch the payload an agent-run mid-turn
     * commit already shipped — with empty prompts/usage, since that commit landed before Stop had
     * computed them — so it can be merged and re-persisted under the same commit hash.</p>
     */
    public Optional<String> getReceiptForCommit(String commitHash) throws IOException, InterruptedException {
        ContractId contractId = getAuditContractId();
        String methodArgs = JSON.writeValueAsString(Map.of("commit_hash", commitHash));
        TransactionResult resp = execute(contractId, "get_receipt_for_commit", methodArgs, false, false);
        return parseGetReceiptForCommitResult(resp.getTxnResult());
    }

    /**
     * Decode the {@code txn_result} of a {@code get_receipt_for_commit} call into the receipt
     * content, or an empty {@link Optional} when nothing is persisted for the commit.
     *
     * <p>The value is double-wrapped: the platform puts every contract call's result in an
     * {@code {"Ok": ...}}/{@code {"Err": ...}} envelope, and "Ok"'s value is itself the callee's
     * return value <em>re-serialized to a JSON string</em> rather than embedded directly. So this
     * needs two decode passes: unwrap the envelope, then parse the resulting string to reach the
     * actual optional receipt.</p>
     */
    static Optional<String> parseGetReceiptForCommitResult(String txnResult) {
        JsonNode envelope;
        try {
            envelope = JSON.readTree(txnResult);
        } catch (JsonProcessingException e) {
            throw new RuntimeException("failed to parse get_receipt_for_commit response: " + e.getMessage(), e);
        }
        if (envelope == null || envelope.isMissingNode()) {
            throw new RuntimeException("failed to parse get_receipt_for_commit response: empty result");
        }
        if (envelope.has("Err")) {
            throw new RuntimeException("get_receipt_for_commit returned an error: " + envelope.get("Err"));
        }

        JsonNode okValue = envelope.has("Ok") ? envelope.get("Ok") : envelope;
        if (okValue.isNull()) {
            return Optional.empty();
        }

        JsonNode inner = okValue;
        if (okValue.isTextual()) {
            try {
                inner = JSON.readTree(okValue.asText());
            } catch (JsonProcessingException e) {
                throw new RuntimeException(
                    "failed to parse get_receipt_for_commit inner value: " + e.getMessage(), e);
            }
        }

        if (inner == null || inner.isNull() || inner.isMissingNode()) {
            return Optional.empty();
        }
        if (inner.isTextual()) {
            return Optional.of(inner.asText());
        }
        throw new RuntimeException("unexpected get_receipt_for_commit payload shape: " + inner);
    }

    /**
     * Return the number of HD-derived accounts.
     *
     * <p>Thread-safe: acquires the wallet lock before reading the wallet.</p>
     */
    public int derivedAccountCount() {
        walletLock.lock();
        try {
            return wallet.derivedAccountCount();
        } finally {
            walletLock.unlock();
        }
    }

    /**
     * Return the number of externally imported accounts.
     *
     * <p>Thread-safe: acquires the wallet lock before reading the wallet.</p>
     */
    public int externalAccountCount() {
        walletLock.lock();
        try {
            return wallet.externalAccountCount();
        } finally {
            walletLock.unlock();
        }
    }

    /**
     * Execute a contract method and return the transaction result.
     */
    public TransactionResult execute(ContractId contractId, String methodName, String methodArgs, boolean shouldHideArgs)
        throws IOException, InterruptedException {
        return execute(contractId, methodName, methodArgs, shouldHideArgs, !shouldHideArgs);
    }

    /**
     * Execute a contract method and return the transaction result, choosing the blocking mode
     * explicitly. Callers that need the contract's return value must pass
     * {@code isNonBlocking = false}, otherwise the result comes back before the transaction has
     * been applied and {@code txnResult} is empty.
     */
    public TransactionResult execute(ContractId contractId, String methodName, String methodArgs,
                                     boolean shouldHideArgs, boolean isNonBlocking)
        throws IOException, InterruptedException {
        semaphore.acquire();
        try {
            String fromAddr;
            String toAddr;
            String publicKeyHex;
            String signature;

            OrgContext org;

            walletLock.lock();
            try {
                fromAddr = wallet.getAddress();
                toAddr = fromAddr;
                publicKeyHex = Utils.bytesToHex(wallet.getPublicKeyUncompressed());
                // Snapshot the wallet's active org under the same lock as the
                // address it is paired with.
                org = OrgContext.fromOrgInfo(wallet.org());
            } finally {
                walletLock.unlock();
            }

            int weilpodCounter = contractId.podCounter();
            long nonce = Utils.currentTimeMillis();
            String salt = UUID.randomUUID().toString();

            TransactionHeader header = new TransactionHeader(
                nonce, publicKeyHex, fromAddr, toAddr, null, weilpodCounter, 0, salt, org);

            Map<String, Object> args = new LinkedHashMap<>();
            args.put("contract_address", contractId.toString());
            args.put("contract_method", methodName);
            args.put("contract_input_bytes", methodArgs);
            args.put("should_hide_args", shouldHideArgs);

            Map<String, Object> userTxn = new TreeMap<>();
            userTxn.put("contract_address", contractId.toString());
            userTxn.put("contract_input_bytes", methodArgs);
            userTxn.put("contract_method", methodName);
            userTxn.put("should_hide_args", shouldHideArgs);
            userTxn.put("type", "SmartContractExecutor");

            Map<String, Object> payload = new TreeMap<>();
            payload.put("from_addr", fromAddr);
            payload.put("nonce", nonce);
            payload.put("salt", salt);
            payload.put("to_addr", toAddr);
            payload.put("user_txn", userTxn);

            // `org` is included **only when present**, mirroring the node's
            // compute_verify_digest_for_execute. This conditionality preserves
            // compatibility: a wallet with no active org produces exactly the
            // bytes it did before org existed, so already-signed transactions
            // still verify. Putting a null org in unconditionally would change
            // the digest for every org-less transaction at once.
            //
            // The enclosing TreeMap places the key correctly regardless of
            // where it is inserted here.
            if (org != null) {
                payload.put("org", org.toMap());
            }

            String canonicalJson = JSON.writeValueAsString(payload);

            if (remoteSigning) {
                signature = signMessage(payload);
            } else {
                walletLock.lock();
                try {
                    signature = wallet.sign(canonicalJson.getBytes(java.nio.charset.StandardCharsets.UTF_8));
                } finally {
                    walletLock.unlock();
                }
            }

            header.setSignature(signature);

            header.setCreationTime(Utils.currentTimeMillis());
            Verifier verifier = new Verifier();
            UserTransaction userTxnObj = new UserTransaction(
                "SmartContractExecutor", contractId, methodName, methodArgs, shouldHideArgs);
            TransactionPayload txn = new TransactionPayload(false, header, verifier, userTxnObj);
            SubmitTxnRequest req = new SubmitTxnRequest(txn);

            return PlatformApi.submitTransaction(req, httpClient, sentinelHost, isNonBlocking);
        } finally {
            semaphore.release();
        }
    }

    @Override
    public void close() {
        // HttpClient doesn't need explicit close in Java 11+
    }

    /**
     * Return the wallet signature Sentinel produces for {@code payload}.
     *
     * <p>Each request carries a fresh proof from the agent auth key:
     * {@code { identity, timestamp, signature, payload }}, where the signature
     * covers {@code REMOTE_SIGN:}, the identity, the time in milliseconds and
     * the SHA-256 of the payload's canonical JSON. Sentinel looks the wallet up
     * by identity, checks that proof against the identity's registered auth
     * key and a short time window, and only then signs.</p>
     */
    public String signMessage(Map<String, Object> payload) throws IOException, InterruptedException {
        if (!remoteSigning || agentId == null || authSigner == null) {
            throw new IllegalStateException(
                "remote signing needs an agent identity client: use WeilClient.fromIdentity(identity, authSigner)");
        }

        // Sorted, compact JSON: the exact bytes Sentinel rebuilds and hashes.
        String payloadJson = CANONICAL_JSON.writeValueAsString(payload);
        long timestamp = System.currentTimeMillis();
        String proof = signWith(authSigner, remoteSignMessage(agentId, timestamp, payloadJson));
        // The payload is embedded as those same bytes, not serialized again.
        String body = "{\"identity\":" + JSON.writeValueAsString(agentId)
            + ",\"timestamp\":" + timestamp
            + ",\"signature\":" + JSON.writeValueAsString(proof)
            + ",\"payload\":" + payloadJson + "}";

        HttpRequest request = HttpRequest.newBuilder()
            .uri(URI.create(sentinelHost.replaceAll("/$", "") + "/sign_payload"))
            .timeout(Duration.ofSeconds(60))
            .header("Content-Type", "application/json")
            .POST(HttpRequest.BodyPublishers.ofString(body, StandardCharsets.UTF_8))
            .build();

        HttpResponse<String> response = httpClient.send(request, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
        if (response.statusCode() < 200 || response.statusCode() >= 300) {
            throw new RuntimeException("remote signing failed: HTTP " + response.statusCode() + " " + response.body());
        }

        JsonNode result = JSON.readTree(response.body());
        if (result.isObject() && result.has("signature")) {
            return result.get("signature").asText();
        }
        if (result.isTextual()) {
            return result.asText();
        }
        throw new RuntimeException("remote signing failed: response missing signature");
    }
}
