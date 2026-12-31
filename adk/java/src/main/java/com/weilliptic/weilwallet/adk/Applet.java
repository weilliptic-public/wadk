package com.weilliptic.weilwallet.adk;

import com.weilliptic.weilwallet.AppletId;
import com.weilliptic.weilwallet.WeilClient;

import java.io.IOException;
import java.util.Objects;

/**
 * Identifies an applet, either by applet address or by service name.
 *
 * <p>Mirrors {@code weiladk.Applet} in the Go SDK. Name lookups go through
 * Sentinel's {@code /get_applet_address}.</p>
 */
public final class Applet {

    /** Domain that systemic applets are registered under. */
    public static final String SYSTEMIC_DOMAIN = "weil";

    private final AppletId id;
    private final String name;

    private Applet(AppletId id, String name) {
        this.id = id;
        this.name = name;
    }

    /** Refer to an applet by its applet address. */
    public static Applet byId(AppletId appletId) {
        return new Applet(Objects.requireNonNull(appletId, "appletId"), null);
    }

    /** Refer to an applet by service name, e.g. {@code "counter::acme"}. */
    public static Applet byName(String svcName) {
        return new Applet(null, Objects.requireNonNull(svcName, "svcName"));
    }

    /** Shorthand for a systemic applet: {@code systemic("auditor")} is {@code auditor::weil}. */
    public static Applet systemic(String name) {
        return byName(name + "::" + SYSTEMIC_DOMAIN);
    }

    /** The systemic auditor applet. */
    public static Applet auditor() {
        return systemic("auditor");
    }

    /** The systemic Pensieve graph-memory applet. */
    public static Applet pensieve() {
        return systemic("pensieve");
    }

    public AppletId id() {
        return id;
    }

    public String name() {
        return name;
    }

    /**
     * Resolve to an applet address, asking Sentinel when this is a name reference.
     */
    public AppletId resolve(String sentinelHost, String walletAddr)
        throws IOException, InterruptedException {
        if (id != null) {
            return id;
        }
        return WeilClient.resolveApplet(name, sentinelHost, walletAddr);
    }

    @Override
    public String toString() {
        return id != null ? id.toString() : name;
    }
}
