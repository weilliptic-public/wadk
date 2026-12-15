package com.weilliptic.weilwallet.adk;

import com.fasterxml.jackson.core.type.TypeReference;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import com.fasterxml.jackson.databind.node.ArrayNode;
import com.fasterxml.jackson.databind.node.ObjectNode;
import com.google.adk.agents.ReadonlyContext;
import com.google.adk.tools.BaseTool;
import com.google.adk.tools.BaseToolset;
import com.google.adk.tools.ToolContext;
import com.google.genai.types.FunctionDeclaration;
import com.google.genai.types.Schema;
import com.google.genai.types.Type;

import io.reactivex.rxjava3.core.Flowable;
import io.reactivex.rxjava3.core.Single;

import java.util.ArrayList;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Optional;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;

public final class PensieveTools {

    private static final ObjectMapper JSON = new ObjectMapper();

    private static final Set<String> WRITING =
        Set.of("remember_entity", "remember_relation", "remember_batch", "add_observations");
    private static final Set<String> FORGETTING =
        Set.of("forget_observations", "forget_entities", "forget_relation");
    private static final Set<String> READING =
        Set.of("recall_entity", "search_memory", "traverse", "list_relation_types", "recall_graph");

    private PensieveTools() {}

    public static boolean isMemoryTool(Object tool) {
        return tool instanceof PensieveTool || tool instanceof PensieveToolset;
    }

    public static BaseToolset all(WeilIdentity identity) {
        return all(new Pensieve(identity));
    }

    public static BaseToolset all(Pensieve memory) {
        return toolset(memory, null);
    }

    public static BaseToolset writing(Pensieve memory) {
        return toolset(memory, WRITING);
    }

    public static BaseToolset forgetting(Pensieve memory) {
        return toolset(memory, FORGETTING);
    }

    public static BaseToolset reading(Pensieve memory) {
        return toolset(memory, READING);
    }

    private static BaseToolset toolset(Pensieve memory, Set<String> only) {
        Objects.requireNonNull(memory, "memory");
        return new PensieveToolset(memory::tools, memory::invoke, only);
    }

    @FunctionalInterface
    interface Lister {
        JsonNode tools() throws Exception;
    }

    @FunctionalInterface
    interface Memory {
        JsonNode invoke(String method, Map<String, ?> arguments) throws Exception;
    }

    static final class PensieveToolset implements BaseToolset {

        static final long STARTUP_WAIT_SECONDS = 5;

        private final Lister lister;
        private final Memory memory;
        private final Set<String> only;
        private volatile List<BaseTool> tools;
        private volatile CompletableFuture<List<BaseTool>> startup;

        PensieveToolset(Lister lister, Memory memory, Set<String> only) {
            this.lister = lister;
            this.memory = memory;
            this.only = only;
            CompletableFuture<List<BaseTool>> first = CompletableFuture.supplyAsync(this::fetch);
            this.startup = first;
            try {
                first.get(STARTUP_WAIT_SECONDS, TimeUnit.SECONDS);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            } catch (ExecutionException | TimeoutException e) {
                System.err.println("[weil] memory tools not loaded at startup; retrying on first use");
            }
        }

        @Override
        public Flowable<BaseTool> getTools(ReadonlyContext context) {
            return Flowable.defer(() -> Flowable.fromIterable(load()));
        }

        synchronized List<BaseTool> load() {
            if (tools != null) {
                return tools;
            }
            CompletableFuture<List<BaseTool>> first = startup;
            if (first != null) {
                startup = null;
                List<BaseTool> got = first.join();
                if (got != null) {
                    return got;
                }
            }
            List<BaseTool> got = fetch();
            return got != null ? got : List.of();
        }

        private List<BaseTool> fetch() {
            try {
                List<BaseTool> built = build(memory, lister.tools(), only);
                tools = built;
                return built;
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return null;
            } catch (Exception e) {
                System.err.println("[weil] memory tools unavailable for now: " + e.getMessage());
                return null;
            }
        }

        @Override
        public void close() {}
    }

    static List<BaseTool> build(Memory memory, JsonNode list, Set<String> only) {
        for (int depth = 0; list != null && list.isTextual() && depth < 3; depth++) {
            try {
                list = JSON.readTree(list.asText());
            } catch (Exception e) {
                throw new IllegalArgumentException("memory tool list is not JSON", e);
            }
        }
        if (list == null || !list.isArray()) {
            throw new IllegalArgumentException("memory tool list is not a JSON array");
        }
        List<BaseTool> tools = new ArrayList<>();
        for (JsonNode entry : list) {
            JsonNode function = entry.has("function") ? entry.get("function") : entry;
            String name = function.path("name").asText("");
            if (name.isEmpty() || (only != null && !only.contains(name))) {
                continue;
            }
            tools.add(new PensieveTool(memory, name,
                function.path("description").asText("").trim(),
                withoutAgentId(function.path("parameters"))));
        }
        return List.copyOf(tools);
    }

    private static JsonNode withoutAgentId(JsonNode parameters) {
        if (!parameters.isObject()) {
            ObjectNode empty = JSON.createObjectNode().put("type", "object");
            empty.putObject("properties");
            return empty;
        }
        ObjectNode copy = parameters.deepCopy();
        if (copy.get("properties") instanceof ObjectNode props) {
            props.remove("agent_id");
        }
        if (copy.get("required") instanceof ArrayNode required) {
            for (Iterator<JsonNode> it = required.elements(); it.hasNext(); ) {
                if ("agent_id".equals(it.next().asText())) {
                    it.remove();
                }
            }
        }
        return copy;
    }

    static Schema schema(JsonNode node) {
        Type.Known kind = type(node);
        Schema.Builder b = Schema.builder().type(kind);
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
        if (kind == Type.Known.ARRAY) {
            JsonNode items = node.get("items");
            b.items(items != null && items.isObject()
                ? schema(items)
                : Schema.builder().type(Type.Known.STRING).build());
        } else if (kind == Type.Known.OBJECT) {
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
        return b.build();
    }

    private static Type.Known type(JsonNode node) {
        return switch (node.path("type").asText("")) {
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
                return value instanceof String || value instanceof Map || value instanceof List
                    ? value : String.valueOf(value);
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
