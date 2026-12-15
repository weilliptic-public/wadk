package com.weilliptic.weilwallet.adk;

import com.google.adk.models.LlmResponse;
import com.google.genai.types.GenerateContentResponseUsageMetadata;

import com.weilliptic.weilwallet.OrgInfo;

import java.time.ZoneOffset;
import java.time.format.DateTimeFormatter;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Optional;

/**
 * Records each model call's token usage on {@code agent_registry::weil}, as
 * the Python SDK does: {@code record_agent_token_usage(org, subgroup, model,
 * usage, timestamp)}, signed by the agent that made the call, so the
 * registry adds it to the agent's, the subgroup's and the organisation's
 * burn.
 *
 * <p>One call per model response ({@link Hook#AFTER_MODEL}), whether that
 * response asked for tools or was the final answer, so each response is
 * counted once. A streamed reply is counted once, from its whole response:
 * the plugin does not pass on its partial chunks. Nothing is sent for a
 * response with no token counts, or from a wallet with no organisation,
 * which the registry would refuse.</p>
 *
 * <p>{@code usage} is the registry's {@code TokenUsage}: {@code input_tokens}
 * is the prompt (with any tool-use prompt) and {@code output_tokens} the
 * reply (with any thinking), as Python sums them. {@code model} is the model
 * that answered when the reply names it, else the one the agent asked for;
 * {@code timestamp} is when the response arrived, in UTC.</p>
 *
 * <p>Sent fire-and-forget on the plugin's dispatcher, like the audit trail:
 * usage that cannot be recorded is reported, never stops the agent.</p>
 */
public final class UsageAction {

    /** The applet usage is recorded on: {@code agent_registry::weil}. */
    public static final Applet REGISTRY = Applet.systemic("agent_registry");

    /** Python's {@code isoformat(timespec="milliseconds")} in UTC, e.g. {@code 2026-11-15T10:02:11.123Z}. */
    private static final DateTimeFormatter TIMESTAMP =
        DateTimeFormatter.ofPattern("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'").withZone(ZoneOffset.UTC);

    private UsageAction() {}

    /** Record every model response's token usage, as {@link Weil#plugin} does. */
    public static WeilAction defaults() {
        return builder().done();
    }

    /** The action preset, to adjust, e.g. {@code .when(...)} to record only some agents. */
    public static WeilAction.Builder builder() {
        return WeilAction.named("usage")
            .on(Hook.AFTER_MODEL)
            .nonBlocking()
            .build(UsageAction::call);
    }

    /** The {@code record_agent_token_usage} call for this response, or null when there is none to make. */
    static Call call(WeilEvent ev) {
        Map<String, Object> usage = tokenUsage(ev.llmResponse());
        if (usage == null || ev.identity() == null) {
            return null;
        }
        OrgInfo org = ev.identity().client().org();
        if (org == null || org.name() == null || org.name().isBlank()) {
            return null; // the registry keys usage on the organisation
        }
        Map<String, Object> args = new LinkedHashMap<>();
        args.put("org", org.name());
        args.put("subgroup", org.subgroup() == null || org.subgroup().isBlank() ? null : org.subgroup());
        args.put("model", model(ev));
        args.put("usage", usage);
        args.put("timestamp", TIMESTAMP.format(ev.time()));
        return Call.to(REGISTRY, "record_agent_token_usage")
            .args(args)
            .hideArgs(false)
            .fireAndForget(true)
            .build();
    }

    /**
     * The registry's {@code TokenUsage} for {@code response}: {@code
     * {"input_tokens", "output_tokens"}}, or null when it reports no tokens.
     */
    static Map<String, Object> tokenUsage(LlmResponse response) {
        GenerateContentResponseUsageMetadata meta =
            response == null ? null : response.usageMetadata().orElse(null);
        if (meta == null) {
            return null;
        }
        long input = count(meta.promptTokenCount()) + count(meta.toolUsePromptTokenCount());
        long output = count(meta.candidatesTokenCount()) + count(meta.thoughtsTokenCount());
        if (input == 0 && output == 0) {
            return null;
        }
        Map<String, Object> usage = new LinkedHashMap<>();
        usage.put("input_tokens", input);
        usage.put("output_tokens", output);
        return usage;
    }

    private static long count(Optional<Integer> value) {
        return value.map(v -> Math.max(0, v)).orElse(0);
    }

    /** The model that answered, else the one the agent asked for, else {@code "unknown"} as Python sends. */
    private static String model(WeilEvent ev) {
        String model = ev.llmResponse() == null ? null : ev.llmResponse().modelVersion().orElse(null);
        if (model == null || model.isBlank()) {
            model = ev.model();
        }
        return model == null || model.isBlank() ? "unknown" : model;
    }
}
