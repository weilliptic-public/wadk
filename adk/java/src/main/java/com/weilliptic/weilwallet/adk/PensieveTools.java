package com.weilliptic.weilwallet.adk;

import com.fasterxml.jackson.core.type.TypeReference;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import com.google.adk.tools.BaseTool;
import com.google.adk.tools.ToolContext;
import com.google.genai.types.FunctionDeclaration;
import com.google.genai.types.Schema;
import com.google.genai.types.Type;

import io.reactivex.rxjava3.core.Single;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Optional;
import java.util.Set;

/**
 * The Pensieve graph memory, as tools a model can call.
 *
 * <p>The twelve tools come from {@link PensieveToolList}, which holds them as
 * the applet declares them: each one's name, description and parameters are
 * those of the Pensieve applet's method of the same name, without
 * {@code agent_id}. A call goes to that method
 * with the model's arguments as they are, through {@link Pensieve#invoke}, which
 * adds this wallet's {@code agent_id}; so the model cannot reach another
 * agent's memory, and nothing between the model and the applet drops an
 * argument. Building the tools makes no network call.</p>
 *
 * <p>When the applet changes a method, change its definition in
 * {@link PensieveToolList} to match.
 * An optional parameter the definition lacks only goes unused; a required one
 * it lacks makes that tool's calls fail with the applet's error, which the
 * model is shown.</p>
 *
 * <pre>{@code
 * LlmAgent agent = LlmAgent.builder()
 *     .name("travel_planner")
 *     .model(model)
 *     .tools(PensieveTools.all(identity))
 *     .build();
 * }</pre>
 *
 * <p>Each call waits for the applet, so twelve available tools mean a chain
 * round-trip whenever the model reaches for one. {@link #reading} and
 * {@link #writing} hand out subsets for an agent that only needs part of it.</p>
 */
public final class PensieveTools {

    private static final ObjectMapper JSON = new ObjectMapper();

    private static final Set<String> WRITING =
        Set.of("remember_entity", "remember_relation", "remember_batch", "add_observations");
    private static final Set<String> FORGETTING =
        Set.of("forget_observations", "forget_entities", "forget_relation");
    private static final Set<String> READING =
        Set.of("recall_entity", "search_memory", "traverse", "list_relation_types", "recall_graph");

    private PensieveTools() {}

    /** Whether {@code tool} is one of these memory tools. */
    public static boolean isMemoryTool(Object tool) {
        return tool instanceof PensieveTool;
    }

    /** Every tool, over the agent's own memory. */
    public static List<BaseTool> all(WeilIdentity identity) {
        return all(new Pensieve(identity));
    }

    /** Every tool, over a given memory. */
    public static List<BaseTool> all(Pensieve memory) {
        return build(Objects.requireNonNull(memory, "memory")::invoke, null);
    }

    /** The writing tools: remember_entity, remember_relation, remember_batch, add_observations. */
    public static List<BaseTool> writing(Pensieve memory) {
        return build(Objects.requireNonNull(memory, "memory")::invoke, WRITING);
    }

    /** The deleting tools: forget_observations, forget_entities, forget_relation. */
    public static List<BaseTool> forgetting(Pensieve memory) {
        return build(Objects.requireNonNull(memory, "memory")::invoke, FORGETTING);
    }

    /** The reading tools: recall_entity, search_memory, traverse, list_relation_types, recall_graph. */
    public static List<BaseTool> reading(Pensieve memory) {
        return build(Objects.requireNonNull(memory, "memory")::invoke, READING);
    }

    // ── Internals ────────────────────────────────────────────────────────────

    /** Where a tool's call goes: an applet method by name, with its arguments. */
    @FunctionalInterface
    interface Memory {
        JsonNode invoke(String method, Map<String, ?> arguments) throws Exception;
    }

    /** One tool per definition, or only those named in {@code only}. */
    static List<BaseTool> build(Memory memory, Set<String> only) {
        List<BaseTool> tools = new ArrayList<>();
        for (PensieveToolList.Definition d : PensieveToolList.TOOLS) {
            if (only == null || only.contains(d.name())) {
                tools.add(new PensieveTool(memory, d.name(), d.description(), d.parameters()));
            }
        }
        return List.copyOf(tools);
    }

    /** A JSON Schema node, as the model's function declaration takes it. */
    static Schema schema(JsonNode node) {
        Schema.Builder b = Schema.builder().type(type(node));
        String description = node.path("description").asText("").trim();
        if (!description.isEmpty()) {
            b.description(description);
        }
        JsonNode enumValues = node.get("enum");
        if (enumValues != null && enumValues.isArray()) {
            List<String> values = new ArrayList<>();
            enumValues.forEach(v -> values.add(v.asText()));
            b.enum_(values);
        }
        switch (type(node)) {
            case ARRAY -> {
                JsonNode items = node.get("items");
                // A model API needs the item type; the applet leaves some lists
                // (an entity's observations) untyped, and they hold text.
                b.items(items != null && items.isObject()
                    ? schema(items)
                    : Schema.builder().type(Type.Known.STRING).build());
            }
            case OBJECT -> {
                JsonNode props = node.get("properties");
                if (props != null && props.isObject() && props.size() > 0) {
                    Map<String, Schema> properties = new LinkedHashMap<>();
                    props.fields().forEachRemaining(f -> properties.put(f.getKey(), schema(f.getValue())));
                    b.properties(properties);
                }
                JsonNode required = node.get("required");
                if (required != null && required.isArray() && required.size() > 0) {
                    List<String> names = new ArrayList<>();
                    required.forEach(r -> names.add(r.asText()));
                    b.required(names);
                }
            }
            default -> { }
        }
        return b.build();
    }

    private static Type.Known type(JsonNode node) {
        String t = node.path("type").asText("");
        return switch (t) {
            case "string" -> Type.Known.STRING;
            case "integer" -> Type.Known.INTEGER;
            case "number" -> Type.Known.NUMBER;
            case "boolean" -> Type.Known.BOOLEAN;
            case "array" -> Type.Known.ARRAY;
            case "object" -> Type.Known.OBJECT;
            default -> node.has("properties") ? Type.Known.OBJECT
                : node.has("items") ? Type.Known.ARRAY : Type.Known.STRING;
        };
    }

    /**
     * Bring a model's argument to the shape {@code schema} declares, where a
     * model commonly gets it slightly wrong: an object or list sent as JSON
     * text, a single item where a list is declared, a number sent as text.
     * Anything else is passed on untouched for the applet to judge.
     */
    static Object coerce(Object value, JsonNode schema) {
        if (value == null || schema == null || !schema.isObject()) {
            return value;
        }
        switch (type(schema)) {
            case OBJECT -> {
                if (value instanceof String text && text.trim().startsWith("{")) {
                    Object parsed = parse(text);
                    if (parsed != null) {
                        value = parsed;
                    }
                }
                JsonNode props = schema.get("properties");
                if (value instanceof Map<?, ?> map && props != null && props.isObject()) {
                    Map<String, Object> out = new LinkedHashMap<>();
                    map.forEach((k, v) -> out.put(String.valueOf(k), coerce(v, props.get(String.valueOf(k)))));
                    return out;
                }
                return value;
            }
            case ARRAY -> {
                if (value instanceof String text && text.trim().startsWith("[")) {
                    Object parsed = parse(text);
                    if (parsed != null) {
                        value = parsed;
                    }
                }
                List<?> items = value instanceof List<?> list ? list : List.of(value);
                JsonNode itemSchema = schema.get("items");
                List<Object> out = new ArrayList<>(items.size());
                for (Object item : items) {
                    if (item != null) {
                        out.add(coerce(item, itemSchema));
                    }
                }
                return out;
            }
            case INTEGER -> {
                if (value instanceof Number n) {
                    return n.longValue();
                }
                try {
                    return Long.valueOf(String.valueOf(value).trim());
                } catch (NumberFormatException e) {
                    return value;
                }
            }
            case STRING -> {
                return value instanceof String ? value : String.valueOf(value);
            }
            default -> {
                return value;
            }
        }
    }

    private static Object parse(String text) {
        try {
            return JSON.readValue(text, new TypeReference<Object>() {});
        } catch (Exception e) {
            return null;
        }
    }

    /**
     * One memory method, declared as the applet declares it and called with
     * the model's arguments as they are.
     */
    private static final class PensieveTool extends BaseTool {

        private final Memory memory;
        private final JsonNode parameters;
        private final FunctionDeclaration declaration;

        PensieveTool(Memory memory, String name, String description, JsonNode parameters) {
            super(name, description);
            this.memory = memory;
            this.parameters = parameters;
            this.declaration = FunctionDeclaration.builder()
                .name(name)
                .description(description)
                .parameters(schema(parameters))
                .build();
        }

        @Override
        public Optional<FunctionDeclaration> declaration() {
            return Optional.of(declaration);
        }

        @Override
        public Single<Map<String, Object>> runAsync(Map<String, Object> args, ToolContext context) {
            return Single.fromCallable(() -> invoke(args));
        }

        /**
         * Hand the model either the applet's answer or the reason it failed.
         *
         * <p>A refusal is returned rather than thrown so the model can explain
         * it, or correct its call, as {@link WeilA2A#remoteTool} does with a
         * remote agent's error.</p>
         */
        private Map<String, Object> invoke(Map<String, Object> args) {
            try {
                JsonNode result = memory.invoke(name(), arguments(args));
                Map<String, Object> out = new LinkedHashMap<>();
                out.put("result", result);
                return out;
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return Map.of("error", name() + " was interrupted");
            } catch (Exception e) {
                return Map.of("error", name() + " failed: " + e.getMessage());
            }
        }

        /** The model's arguments, each brought to its declared shape; undeclared ones pass as they are. */
        private Map<String, Object> arguments(Map<String, Object> args) {
            Map<String, Object> out = new LinkedHashMap<>();
            if (args == null) {
                return out;
            }
            JsonNode props = parameters.path("properties");
            args.forEach((key, value) -> {
                if (!"agent_id".equals(key)) {
                    out.put(key, coerce(value, props.get(key)));
                }
            });
            return out;
        }
    }
}
