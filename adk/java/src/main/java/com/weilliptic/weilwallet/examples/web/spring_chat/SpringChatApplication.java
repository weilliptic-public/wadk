package com.weilliptic.weilwallet.examples.web.spring_chat;


import org.springframework.boot.SpringApplication;
import org.springframework.boot.autoconfigure.SpringBootApplication;

import java.util.Map;

/**
 * ADK's {@code examples/spring_chat}: a Spring Boot app with a browser chat
 * window backed by an ADK agent, with a Weil identity.
 *
 * <p>The agent is ADK's, with three changes. Its model is
 * {@link com.weilliptic.weilwallet.adk.WeilAgentSetup#model()}, so it
 * follows {@code MODEL_PROVIDER} in {@code .env} like every other example,
 * where ADK's goes through a Spring AI starter. Its runner is
 * {@link Weil#runner}, so every turn is audited and traced under the agent's
 * wallet. And it has graph memory, so it remembers the user across page
 * reloads, where ADK's forgets everything with the session.</p>
 *
 * <pre>
 *   mvn -q compile exec:java \
 *       -Dexec.mainClass=com.weilliptic.weilwallet.examples.web.spring_chat.SpringChatApplication
 * </pre>
 *
 * <p>Then open <a href="http://localhost:8080">http://localhost:8080</a>.
 * Override the port with {@code --server.port=9000}.</p>
 */
@SpringBootApplication
public class SpringChatApplication {

    public static void main(String[] args) {
        // The agent auth key signs Sentinel's challenges. With no signer, it is read
        // from WEIL_AGENT_SECRET_KEY. To keep it elsewhere (a KMS, Vault, an HSM, ...),
        // pass your own signer before the agent starts. Example implementation; replace
        // its body with a call to wherever you keep the key. It must return the 64-byte
        // secp256k1 signature (r || s) over SHA-256 of `message`, as 128 hex characters.
        //
        // Weil.useAuthSigner(message -> {
        //     org.bitcoinj.core.ECKey authKey = org.bitcoinj.core.ECKey.fromPrivate(
        //         com.weilliptic.weilwallet.Utils.hexToBytes(System.getenv("WEIL_AGENT_SECRET_KEY")));
        //     org.bitcoinj.core.ECKey.ECDSASignature sig =
        //         authKey.sign(org.bitcoinj.core.Sha256Hash.of(message));   // SHA-256, low-S
        //     return String.format("%064x%064x", sig.r, sig.s);              // r || s
        // });

        SpringApplication app = new SpringApplication(SpringChatApplication.class);
        app.setDefaultProperties(Map.of(
            // This module holds several web apps, so each serves its own page.
            "spring.web.resources.static-locations", "classpath:/com/weilliptic/weilwallet/examples/web/spring_chat/",
            // The chat endpoint has no authentication, so listen on loopback
            // only unless told otherwise.
            "server.address", "${SERVER_ADDRESS:localhost}"));
        app.run(args);
    }
}
