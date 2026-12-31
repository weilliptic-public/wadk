package com.weilliptic.weilwallet.api;

import com.weilliptic.weilwallet.AppletId;

/**
 * User transaction payload for AppletExecutor.
 */
public class UserTransaction {
    private String type = "AppletExecutor";
    private AppletId appletAddress;
    private String appletMethod = "";
    private String appletInputBytes;
    private boolean shouldHideArgs = true;

    public UserTransaction() {}

    public UserTransaction(String type, AppletId appletAddress, String appletMethod,
                            String appletInputBytes, boolean shouldHideArgs) {
        this.type = type != null ? type : "AppletExecutor";
        this.appletAddress = appletAddress;
        this.appletMethod = appletMethod != null ? appletMethod : "";
        this.appletInputBytes = appletInputBytes;
        this.shouldHideArgs = shouldHideArgs;
    }

    public String getType() { return type; }
    public void setType(String type) { this.type = type; }
    public AppletId getAppletAddress() { return appletAddress; }
    public void setAppletAddress(AppletId appletAddress) { this.appletAddress = appletAddress; }
    public String getAppletMethod() { return appletMethod; }
    public void setAppletMethod(String appletMethod) { this.appletMethod = appletMethod; }
    public String getAppletInputBytes() { return appletInputBytes; }
    public void setAppletInputBytes(String appletInputBytes) { this.appletInputBytes = appletInputBytes; }
    public boolean isShouldHideArgs() { return shouldHideArgs; }
    public void setShouldHideArgs(boolean shouldHideArgs) { this.shouldHideArgs = shouldHideArgs; }
}
