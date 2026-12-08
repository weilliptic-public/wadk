package com.weilliptic.weilwallet.adk;

import com.fasterxml.jackson.databind.ObjectMapper;
import com.fasterxml.jackson.databind.node.ObjectNode;

import java.util.List;

/**
 * The Pensieve graph-memory tools, as the applet declares them: each one's
 * name, description and parameters (JSON Schema, without {@code agent_id}),
 * in the applet's order. {@link PensieveTools} builds the model's tools from
 * this list and nothing else.
 *
 * <p>The source of truth is the applet itself: mcp-vault
 * {@code rust/pensieve/pensieve.widl}, from which {@code widl_and_update_tools.sh}
 * generates {@code src/tools.rs}, the list its {@code tools} method serves.
 * When that changes, change this file to match; keep the text as the applet
 * has it, since it is what leads the model to call the tools well.</p>
 */
final class PensieveToolList {

    private static final ObjectMapper JSON = new ObjectMapper();

    private PensieveToolList() {}

    /** One tool: the applet method it calls, its description, and its parameters as JSON Schema. */
    record Definition(String name, String description, ObjectNode parameters) {}

    /** The twelve tools, in the applet's order. */
    static final List<Definition> TOOLS = List.of(
        tool("remember_entity",
            "Write one entity into the agent's memory, creating it if it is new. An "
            + "entity with the same name and type that already exists keeps its existing "
            + "observations, gains the new ones, and takes the name and type as written "
            + "now. A different type makes a different entity. Write entities before "
            + "relating them: a relation may only connect entities that already exist.",
            object(
                null,
                List.of("name", "entity_type", "observations"),
                "name", string(
                    "The name of the entity, like \"Olive Garden\" or \"self\". Use \"self\" for facts "
                    + "about the agent or the user it is acting for."),
                "entity_type", string(
                    "The category of the entity, like \"person\", \"restaurant\", \"company\", "
                    + "\"project\" or \"preference\". Use a short, reusable noun, and the same one "
                    + "every time for the same kind of thing: it is part of what identifies the "
                    + "entity. Use \"person\" for \"self\"."),
                "observations", array(
                    "Properties that belong to this entity alone and name nothing else, like "
                    + "\"closes at 10pm on Sundays\" or \"vegetarian\". Keep each atomic so it can be "
                    + "removed independently.\n"
                    + "\n"
                    + "Do NOT put another thing in here. If a fact names a city, a cuisine, a "
                    + "company, a person, a product or any other thing that further facts could "
                    + "attach to, that thing is its own entity joined by a relation — never an "
                    + "observation. \"located in Palo Alto\" is wrong: create a \"Palo Alto\" entity "
                    + "and a located_in relation instead, so that \"what else do I know in Palo "
                    + "Alto\" stays answerable. An observation is invisible to search by "
                    + "relationship and cannot be traversed.",
                    null))),
    
        tool("remember_relation",
            "Connect two existing entities with a directed relation. Writing a relation "
            + "that already exists is a no-op that returns the original.",
            object(
                null,
                List.of("source", "source_type", "relation", "target", "target_type"),
                "source", string(
                    "The name of the entity the relation starts at, like \"self\"."),
                "source_type", string(
                    "The TYPE of the entity the relation starts at: the category noun it was "
                    + "written with, like \"person\" for \"self\". Never the verb."),
                "relation", string(
                    "The predicate, in active voice, like \"likes_restaurant\" or \"works_at\". Reuse "
                    + "predicates across entities so the graph stays queryable."),
                "target", string(
                    "The name of the entity the relation points to, like \"Olive Garden\"."),
                "target_type", string(
                    "The TYPE of the entity the relation points to: the category noun it was "
                    + "written with, like \"restaurant\". Never the verb."))),
    
        tool("remember_batch",
            "Write many entities and relations in one call. Prefer this when storing "
            + "everything learned from a conversation at once: entities are written first, "
            + "so relations in the same payload may reference them.\n"
            + "\n"
            + "Break the input into every distinct thing it names, and join those things "
            + "with relations. A sentence usually contains several entities, not one entity "
            + "with several observations — \"I like Olive Garden, which is in Palo Alto and "
            + "serves Italian\" is four entities (self, Olive Garden, Palo Alto, Italian) "
            + "and three relations. Storing Palo Alto or Italian as text on the restaurant "
            + "would make them unsearchable and untraversable.\n"
            + "\n"
            + "Include every entity a relation references, including \"self\". Each relation "
            + "names both ends by name and type, exactly as the entities are written. A "
            + "relation whose source or target is missing from both memory and this payload "
            + "is skipped and reported.\n"
            + "\n"
            + "`graph_json` is an object with two arrays, sent as plain JSON — not as\n"
            + "a string:\n"
            + "{\n"
            + "\"entities\": [\n"
            + "{\"name\": \"self\", \"entity_type\": \"person\",\n"
            + "\"observations\": [\"vegetarian\"]},\n"
            + "{\"name\": \"Olive Garden\", \"entity_type\": \"restaurant\",\n"
            + "\"observations\": [\"closes at 10pm on Sundays\"]},\n"
            + "{\"name\": \"Palo Alto\", \"entity_type\": \"city\", \"observations\": []},\n"
            + "{\"name\": \"Italian\", \"entity_type\": \"cuisine\", \"observations\": []}\n"
            + "],\n"
            + "\"relations\": [\n"
            + "{\"source\": \"self\", \"source_type\": \"person\",\n"
            + "\"relation\": \"likes_restaurant\",\n"
            + "\"target\": \"Olive Garden\", \"target_type\": \"restaurant\"},\n"
            + "{\"source\": \"Olive Garden\", \"source_type\": \"restaurant\",\n"
            + "\"relation\": \"located_in\",\n"
            + "\"target\": \"Palo Alto\", \"target_type\": \"city\"},\n"
            + "{\"source\": \"Olive Garden\", \"source_type\": \"restaurant\",\n"
            + "\"relation\": \"serves_cuisine\",\n"
            + "\"target\": \"Italian\", \"target_type\": \"cuisine\"}\n"
            + "]\n"
            + "}\n"
            + "\n"
            + "Within one call, every entity and relation is checked on its own: one that "
            + "cannot be written is listed in `skipped` with the reason, and the rest are "
            + "still written.",
            object(
                null,
                List.of("graph_json"),
                "graph_json", object(
                    "The entities and relations to write, as the object described above.",
                    List.of("entities", "relations"),
                    "entities", array(
                        "The entities to write. They are written before the relations, so a relation "
                        + "may point at an entity introduced here.",
                        object(
                            "One entity to write with `remember_batch`.",
                            List.of("name", "entity_type", "observations"),
                            "name", string(
                                "The name of the entity, like \"Olive Garden\" or \"self\"."),
                            "entity_type", string(
                                "The category of the entity, like \"restaurant\"."),
                            "observations", array(
                                "Facts about the entity, one per item, like \"closes at 10pm on Sundays\". May "
                                + "be empty.",
                                null))),
                    "relations", array(
                        "The relations to write. Both ends must be in memory or in `entities`.",
                        object(
                            "One relation to write with `remember_batch`: source --relation--> target.\n"
                            + "All five fields are required: the two ends each by name AND type, and the\n"
                            + "verb in `relation`. For \"self likes Olive Garden\":\n"
                            + "{\"source\": \"self\", \"source_type\": \"person\", \"relation\": \"likes_restaurant\",\n"
                            + "\"target\": \"Olive Garden\", \"target_type\": \"restaurant\"}.",
                            List.of("source", "source_type", "relation", "target", "target_type"),
                            "source", string(
                                "The name of the entity the relation starts at, like \"self\"."),
                            "source_type", string(
                                "The TYPE of the entity the relation starts at: the category noun it was "
                                + "written with, like \"person\" for \"self\" or \"ai_assistant\" for \"assistant\". "
                                + "Never the verb — that goes in `relation`."),
                            "relation", string(
                                "The verb (predicate) of the relation, in active voice, like "
                                + "\"likes_restaurant\", \"works_at\" or \"recommended\". Always required."),
                            "target", string(
                                "The name of the entity the relation points to, like \"Olive Garden\"."),
                            "target_type", string(
                                "The TYPE of the entity the relation points to: the category noun it was "
                                + "written with, like \"restaurant\". Never the verb.")))))),
    
        tool("add_observations",
            "Add observations to an entity that already exists. Observations already "
            + "recorded are ignored, so this is safe to call repeatedly.",
            object(
                null,
                List.of("entity", "entity_type", "observations"),
                "entity", string(
                    "The name of the entity to add observations to."),
                "entity_type", string(
                    "The type of that entity, as it was written."),
                "observations", array(
                    "The observations to add.",
                    null))),
    
        tool("forget_observations",
            "Remove specific observations from an entity, leaving the entity and its "
            + "relations in place. Observations that are not present are ignored. Use this "
            + "when a fact is superseded rather than deleting the whole entity.",
            object(
                null,
                List.of("entity", "entity_type", "observations"),
                "entity", string(
                    "The name of the entity to remove observations from."),
                "entity_type", string(
                    "The type of that entity, as it was written."),
                "observations", array(
                    "The observation texts to remove, as they are stored. Case, spacing and "
                    + "punctuation at the end do not matter; every other character does (\"-5\" is "
                    + "not \"5\").",
                    null))),
    
        tool("forget_entities",
            "Delete entities and every relation touching them, in either direction.",
            object(
                null,
                List.of("entities"),
                "entities", array(
                    "The entities to delete, each by name and type.",
                    object(
                        "One entity, named by its name and type.",
                        List.of("name", "entity_type"),
                        "name", string(
                            "The name of the entity, like \"Olive Garden\"."),
                        "entity_type", string(
                            "The type of the entity, like \"restaurant\"."))))),
    
        tool("forget_relation",
            "Delete one relation, leaving both endpoint entities in place. Returns false "
            + "when the relation was not in memory to begin with.",
            object(
                null,
                List.of("source", "source_type", "relation", "target", "target_type"),
                "source", string(
                    "The name of the entity the relation starts at."),
                "source_type", string(
                    "The type of the entity the relation starts at."),
                "relation", string(
                    "The predicate to remove, like \"likes_restaurant\"."),
                "target", string(
                    "The name of the entity the relation points to."),
                "target_type", string(
                    "The type of the entity the relation points to."))),
    
        tool("recall_entity",
            "Read one entity together with every relation that touches it. This is the "
            + "cheapest way to answer \"what do I know about X\".\n"
            + "\n"
            + "The relations name neighbouring entities but do not include their contents. "
            + "If the answer lives on a neighbour — the city a restaurant is in, the "
            + "company a person works at — follow the relation with another recall_entity "
            + "on that target, or use traverse. An entity whose own observations don't "
            + "mention the detail has NOT settled the question: check its relations before "
            + "reporting anything as unknown.",
            object(
                null,
                List.of("name", "entity_type"),
                "name", string(
                    "The name of the entity to read."),
                "entity_type", string(
                    "The type of the entity to read. If unsure, find the entity with "
                    + "search_memory first: its results show each entity's type."))),
    
        tool("search_memory",
            "Find entities whose name, type or observations contain the given text, "
            + "together with the relations running between the matches. Matching is "
            + "case-insensitive substring matching, not semantic search, so search for "
            + "short distinctive words.\n"
            + "\n"
            + "This matches text only. A fact stored as a relation — which city a "
            + "restaurant is in, which cuisine it serves — contains none of the query text "
            + "and will not be found here. Use this to locate a starting entity, then "
            + "traverse from it; do not conclude a fact is missing because this call didn't "
            + "surface it.",
            object(
                null,
                List.of("text"),
                "text", string(
                    "The text to look for, like \"restaurant\" or \"olive\"."),
                "limit", integer(
                    "Maximum number of entities to return. Defaults to 50, so a broad search over "
                    + "a large memory will be truncated — check `truncated` on the result and raise "
                    + "this, or search for something more specific."))),
    
        tool("traverse",
            "Walk the graph outward from one entity and return everything reachable "
            + "within `depth` hops, with the relations connecting them.\n"
            + "\n"
            + "Reach for this first whenever a question spans two things rather than asking "
            + "about one — \"which city is the restaurant I like in\", \"what cuisine does my "
            + "friend's favourite place serve\", \"which company does the person I met work "
            + "for\". Each \"X of Y of Z\" in the question is one hop, and a single "
            + "recall_entity or search_memory cannot cross them. Starting from \"self\" (type "
            + "\"person\") with depth 2 or 3 answers most questions about the user.\n"
            + "\n"
            + "If the start entity is not in memory, the result is empty rather than an "
            + "error. An empty result from \"self\" means nothing has been stored about the "
            + "user yet: that is normal for a new user, so answer without it and do not "
            + "retry or report a problem.",
            object(
                null,
                List.of("start", "start_type"),
                "start", string(
                    "The name of the entity to start walking from."),
                "start_type", string(
                    "The type of the entity to start walking from, like \"person\" for \"self\"."),
                "relation", string(
                    "Only follow this predicate, like \"works_at\". Omit to follow every predicate."),
                "direction", string(
                    "\"out\" to follow relations forward from the start entity, \"in\" to follow them "
                    + "backward, \"both\" to ignore direction. Defaults to \"out\"."),
                "depth", integer(
                    "How many hops to walk, from 1 to 5. Defaults to 2."))),
    
        tool("list_relation_types",
            "List the distinct predicates recorded on an entity, in either direction. "
            + "Call this before traverse to discover which relations are worth following. "
            + "An entity that is not in memory returns an empty list.",
            object(
                null,
                List.of("name", "entity_type"),
                "name", string(
                    "The name of the entity to inspect."),
                "entity_type", string(
                    "The type of the entity to inspect."))),
    
        tool("recall_graph",
            "Read the agent's whole memory graph. Prefer search_memory or traverse once "
            + "the memory is large; this exists to orient at the start of a session or to "
            + "audit what has been stored.\n"
            + "\n"
            + "Always check `truncated` on the result. When it is true the graph did not "
            + "fit and entities were dropped, so counting or listing from that result will "
            + "be short without any other sign that anything is missing.",
            object(
                null,
                List.of(),
                "limit", integer(
                    "Maximum number of entities to return. Defaults to the maximum the applet "
                    + "will return in one response, so omitting it asks for as much as can be sent; "
                    + "pass a smaller number only to ask for less."))));

    private static Definition tool(String name, String description, ObjectNode parameters) {
        return new Definition(name, description, parameters);
    }

    private static ObjectNode string(String description) {
        return JSON.createObjectNode().put("type", "string").put("description", description);
    }

    private static ObjectNode integer(String description) {
        return JSON.createObjectNode().put("type", "integer").put("description", description);
    }

    /** A list; {@code items} null means a list of text. */
    private static ObjectNode array(String description, ObjectNode items) {
        ObjectNode node = JSON.createObjectNode().put("type", "array").put("description", description);
        node.set("items", items != null ? items : JSON.createObjectNode().put("type", "string"));
        return node;
    }

    /** An object: its required properties, then name and schema of each property in turn. */
    private static ObjectNode object(String description, List<String> required, Object... properties) {
        ObjectNode node = JSON.createObjectNode().put("type", "object");
        if (description != null) {
            node.put("description", description);
        }
        ObjectNode props = node.putObject("properties");
        for (int i = 0; i + 1 < properties.length; i += 2) {
            props.set((String) properties[i], (ObjectNode) properties[i + 1]);
        }
        required.forEach(node.putArray("required")::add);
        return node;
    }
}
