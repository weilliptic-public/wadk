package com.weilliptic.weilwallet;

/**
 * Thrown when an applet ID string is invalid.
 */
public class InvalidAppletIdException extends RuntimeException {

    private final String msg;

    public InvalidAppletIdException(String msg) {
        super("invalid applet id: " + msg);
        this.msg = msg;
    }

    public String getMsg() {
        return msg;
    }
}
