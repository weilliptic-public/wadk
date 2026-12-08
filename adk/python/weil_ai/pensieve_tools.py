"""The Pensieve graph-memory tools, as the applet declares them.

Each tool's name, description and parameters (JSON Schema, without
``agent_id``), in the applet's order. :mod:`weil_ai.memory` builds the model's
tools for ADK, LangChain and Strands from this list and nothing else.

The source of truth is the applet itself: mcp-vault
``rust/pensieve/pensieve.widl``, from which ``widl_and_update_tools.sh``
generates ``src/tools.rs``, the list its ``tools`` method serves. When that
changes, change this file to match; keep the text as the applet has it, since
it is what leads the model to call the tools well.
"""

from __future__ import annotations

from typing import Any, Optional


class MemoryToolSpec:
    """One memory tool: the applet method it calls, as the applet declares it."""

    __slots__ = ("name", "description", "parameters")

    def __init__(self, name: str, description: str, parameters: dict[str, Any]) -> None:
        self.name = name
        self.description = description
        self.parameters = parameters


def _tool(name: str, description: str, parameters: dict[str, Any]) -> MemoryToolSpec:
    return MemoryToolSpec(name, description, parameters)


def _string(description: str) -> dict[str, Any]:
    return {"type": "string", "description": description}


def _integer(description: str) -> dict[str, Any]:
    return {"type": "integer", "description": description}


def _array(description: str, items: Optional[dict[str, Any]]) -> dict[str, Any]:
    """A list; *items* ``None`` means a list of text."""
    return {"type": "array", "description": description, "items": items or {"type": "string"}}


def _object(
    description: Optional[str], required: list[str], **properties: dict[str, Any]
) -> dict[str, Any]:
    node: dict[str, Any] = {"type": "object"}
    if description:
        node["description"] = description
    node["properties"] = dict(properties)
    node["required"] = list(required)
    return node


# The twelve tools, in the applet's order.
_TOOLS: list[MemoryToolSpec] = [
    _tool(
        "remember_entity",
        (
            "Write one entity into the agent's memory, creating it if it is new. An "
            "entity with the same name and type that already exists keeps its "
            "existing observations, gains the new ones, and takes the name and type "
            "as written now. A different type makes a different entity. Write "
            "entities before relating them: a relation may only connect entities that "
            "already exist."
        ),
        _object(
            None,
            ['name', 'entity_type', 'observations'],
            name=_string(
                "The name of the entity, like \"Olive Garden\" or \"self\". Use \"self\" for "
                "facts about the agent or the user it is acting for."
            ),
            entity_type=_string(
                "The category of the entity, like \"person\", \"restaurant\", \"company\", "
                "\"project\" or \"preference\". Use a short, reusable noun, and the same one "
                "every time for the same kind of thing: it is part of what identifies the "
                "entity. Use \"person\" for \"self\"."
            ),
            observations=_array(
                (
                    "Properties that belong to this entity alone and name nothing else, like "
                    "\"closes at 10pm on Sundays\" or \"vegetarian\". Keep each atomic so it can "
                    "be removed independently.\n"
                    "\n"
                    "Do NOT put another thing in here. If a fact names a city, a cuisine, a "
                    "company, a person, a product or any other thing that further facts could "
                    "attach to, that thing is its own entity joined by a relation — never an "
                    "observation. \"located in Palo Alto\" is wrong: create a \"Palo Alto\" "
                    "entity and a located_in relation instead, so that \"what else do I know "
                    "in Palo Alto\" stays answerable. An observation is invisible to search by "
                    "relationship and cannot be traversed."
                ),
                None,
            ),
        ),
    ),
    _tool(
        "remember_relation",
        (
            "Connect two existing entities with a directed relation. Writing a "
            "relation that already exists is a no-op that returns the original."
        ),
        _object(
            None,
            ['source', 'source_type', 'relation', 'target', 'target_type'],
            source=_string('The name of the entity the relation starts at, like "self".'),
            source_type=_string(
                "The TYPE of the entity the relation starts at: the category noun it was "
                "written with, like \"person\" for \"self\". Never the verb."
            ),
            relation=_string(
                "The predicate, in active voice, like \"likes_restaurant\" or \"works_at\". "
                "Reuse predicates across entities so the graph stays queryable."
            ),
            target=_string('The name of the entity the relation points to, like "Olive Garden".'),
            target_type=_string(
                "The TYPE of the entity the relation points to: the category noun it was "
                "written with, like \"restaurant\". Never the verb."
            ),
        ),
    ),
    _tool(
        "remember_batch",
        (
            "Write many entities and relations in one call. Prefer this when storing "
            "everything learned from a conversation at once: entities are written "
            "first, so relations in the same payload may reference them.\n"
            "\n"
            "Break the input into every distinct thing it names, and join those "
            "things with relations. A sentence usually contains several entities, not "
            "one entity with several observations — \"I like Olive Garden, which is in "
            "Palo Alto and serves Italian\" is four entities (self, Olive Garden, Palo "
            "Alto, Italian) and three relations. Storing Palo Alto or Italian as text "
            "on the restaurant would make them unsearchable and untraversable.\n"
            "\n"
            "Include every entity a relation references, including \"self\". Each "
            "relation names both ends by name and type, exactly as the entities are "
            "written. A relation whose source or target is missing from both memory "
            "and this payload is skipped and reported.\n"
            "\n"
            "`graph_json` is an object with two arrays, sent as plain JSON — not as\n"
            "a string:\n"
            "{\n"
            "\"entities\": [\n"
            "{\"name\": \"self\", \"entity_type\": \"person\",\n"
            "\"observations\": [\"vegetarian\"]},\n"
            "{\"name\": \"Olive Garden\", \"entity_type\": \"restaurant\",\n"
            "\"observations\": [\"closes at 10pm on Sundays\"]},\n"
            "{\"name\": \"Palo Alto\", \"entity_type\": \"city\", \"observations\": []},\n"
            "{\"name\": \"Italian\", \"entity_type\": \"cuisine\", \"observations\": []}\n"
            "],\n"
            "\"relations\": [\n"
            "{\"source\": \"self\", \"source_type\": \"person\",\n"
            "\"relation\": \"likes_restaurant\",\n"
            "\"target\": \"Olive Garden\", \"target_type\": \"restaurant\"},\n"
            "{\"source\": \"Olive Garden\", \"source_type\": \"restaurant\",\n"
            "\"relation\": \"located_in\",\n"
            "\"target\": \"Palo Alto\", \"target_type\": \"city\"},\n"
            "{\"source\": \"Olive Garden\", \"source_type\": \"restaurant\",\n"
            "\"relation\": \"serves_cuisine\",\n"
            "\"target\": \"Italian\", \"target_type\": \"cuisine\"}\n"
            "]\n"
            "}\n"
            "\n"
            "Within one call, every entity and relation is checked on its own: one "
            "that cannot be written is listed in `skipped` with the reason, and the "
            "rest are still written."
        ),
        _object(
            None,
            ['graph_json'],
            graph_json=_object(
                "The entities and relations to write, as the object described above.",
                ['entities', 'relations'],
                entities=_array(
                    (
                        "The entities to write. They are written before the relations, so a "
                        "relation may point at an entity introduced here."
                    ),
                    _object(
                        "One entity to write with `remember_batch`.",
                        ['name', 'entity_type', 'observations'],
                        name=_string('The name of the entity, like "Olive Garden" or "self".'),
                        entity_type=_string('The category of the entity, like "restaurant".'),
                        observations=_array(
                            (
                                "Facts about the entity, one per item, like \"closes at 10pm on Sundays\". "
                                "May be empty."
                            ),
                            None,
                        ),
                    ),
                ),
                relations=_array(
                    "The relations to write. Both ends must be in memory or in `entities`.",
                    _object(
                        (
                            "One relation to write with `remember_batch`: source --relation--> "
                            "target.\n"
                            "All five fields are required: the two ends each by name AND type, and "
                            "the\n"
                            "verb in `relation`. For \"self likes Olive Garden\":\n"
                            "{\"source\": \"self\", \"source_type\": \"person\", \"relation\": "
                            "\"likes_restaurant\",\n"
                            "\"target\": \"Olive Garden\", \"target_type\": \"restaurant\"}."
                        ),
                        ['source', 'source_type', 'relation', 'target', 'target_type'],
                        source=_string('The name of the entity the relation starts at, like "self".'),
                        source_type=_string(
                            "The TYPE of the entity the relation starts at: the category noun it was "
                            "written with, like \"person\" for \"self\" or \"ai_assistant\" for "
                            "\"assistant\". Never the verb — that goes in `relation`."
                        ),
                        relation=_string(
                            "The verb (predicate) of the relation, in active voice, like "
                            "\"likes_restaurant\", \"works_at\" or \"recommended\". Always required."
                        ),
                        target=_string('The name of the entity the relation points to, like "Olive Garden".'),
                        target_type=_string(
                            "The TYPE of the entity the relation points to: the category noun it was "
                            "written with, like \"restaurant\". Never the verb."
                        ),
                    ),
                ),
            ),
        ),
    ),
    _tool(
        "add_observations",
        (
            "Add observations to an entity that already exists. Observations already "
            "recorded are ignored, so this is safe to call repeatedly."
        ),
        _object(
            None,
            ['entity', 'entity_type', 'observations'],
            entity=_string("The name of the entity to add observations to."),
            entity_type=_string("The type of that entity, as it was written."),
            observations=_array(
                "The observations to add.",
                None,
            ),
        ),
    ),
    _tool(
        "forget_observations",
        (
            "Remove specific observations from an entity, leaving the entity and its "
            "relations in place. Observations that are not present are ignored. Use "
            "this when a fact is superseded rather than deleting the whole entity."
        ),
        _object(
            None,
            ['entity', 'entity_type', 'observations'],
            entity=_string("The name of the entity to remove observations from."),
            entity_type=_string("The type of that entity, as it was written."),
            observations=_array(
                (
                    "The observation texts to remove, as they are stored. Case, spacing and "
                    "punctuation at the end do not matter; every other character does (\"-5\" "
                    "is not \"5\")."
                ),
                None,
            ),
        ),
    ),
    _tool(
        "forget_entities",
        "Delete entities and every relation touching them, in either direction.",
        _object(
            None,
            ['entities'],
            entities=_array(
                "The entities to delete, each by name and type.",
                _object(
                    "One entity, named by its name and type.",
                    ['name', 'entity_type'],
                    name=_string('The name of the entity, like "Olive Garden".'),
                    entity_type=_string('The type of the entity, like "restaurant".'),
                ),
            ),
        ),
    ),
    _tool(
        "forget_relation",
        (
            "Delete one relation, leaving both endpoint entities in place. Returns "
            "false when the relation was not in memory to begin with."
        ),
        _object(
            None,
            ['source', 'source_type', 'relation', 'target', 'target_type'],
            source=_string("The name of the entity the relation starts at."),
            source_type=_string("The type of the entity the relation starts at."),
            relation=_string('The predicate to remove, like "likes_restaurant".'),
            target=_string("The name of the entity the relation points to."),
            target_type=_string("The type of the entity the relation points to."),
        ),
    ),
    _tool(
        "recall_entity",
        (
            "Read one entity together with every relation that touches it. This is "
            "the cheapest way to answer \"what do I know about X\".\n"
            "\n"
            "The relations name neighbouring entities but do not include their "
            "contents. If the answer lives on a neighbour — the city a restaurant is "
            "in, the company a person works at — follow the relation with another "
            "recall_entity on that target, or use traverse. An entity whose own "
            "observations don't mention the detail has NOT settled the question: "
            "check its relations before reporting anything as unknown."
        ),
        _object(
            None,
            ['name', 'entity_type'],
            name=_string("The name of the entity to read."),
            entity_type=_string(
                "The type of the entity to read. If unsure, find the entity with "
                "search_memory first: its results show each entity's type."
            ),
        ),
    ),
    _tool(
        "search_memory",
        (
            "Find entities whose name, type or observations contain the given text, "
            "together with the relations running between the matches. Matching is "
            "case-insensitive substring matching, not semantic search, so search for "
            "short distinctive words.\n"
            "\n"
            "This matches text only. A fact stored as a relation — which city a "
            "restaurant is in, which cuisine it serves — contains none of the query "
            "text and will not be found here. Use this to locate a starting entity, "
            "then traverse from it; do not conclude a fact is missing because this "
            "call didn't surface it."
        ),
        _object(
            None,
            ['text'],
            text=_string('The text to look for, like "restaurant" or "olive".'),
            limit=_integer(
                "Maximum number of entities to return. Defaults to 50, so a broad search "
                "over a large memory will be truncated — check `truncated` on the result "
                "and raise this, or search for something more specific."
            ),
        ),
    ),
    _tool(
        "traverse",
        (
            "Walk the graph outward from one entity and return everything reachable "
            "within `depth` hops, with the relations connecting them.\n"
            "\n"
            "Reach for this first whenever a question spans two things rather than "
            "asking about one — \"which city is the restaurant I like in\", \"what "
            "cuisine does my friend's favourite place serve\", \"which company does the "
            "person I met work for\". Each \"X of Y of Z\" in the question is one hop, "
            "and a single recall_entity or search_memory cannot cross them. Starting "
            "from \"self\" (type \"person\") with depth 2 or 3 answers most questions "
            "about the user.\n"
            "\n"
            "If the start entity is not in memory, the result is empty rather than an "
            "error. An empty result from \"self\" means nothing has been stored about "
            "the user yet: that is normal for a new user, so answer without it and do "
            "not retry or report a problem."
        ),
        _object(
            None,
            ['start', 'start_type'],
            start=_string("The name of the entity to start walking from."),
            start_type=_string('The type of the entity to start walking from, like "person" for "self".'),
            relation=_string(
                "Only follow this predicate, like \"works_at\". Omit to follow every "
                "predicate."
            ),
            direction=_string(
                "\"out\" to follow relations forward from the start entity, \"in\" to follow "
                "them backward, \"both\" to ignore direction. Defaults to \"out\"."
            ),
            depth=_integer("How many hops to walk, from 1 to 5. Defaults to 2."),
        ),
    ),
    _tool(
        "list_relation_types",
        (
            "List the distinct predicates recorded on an entity, in either direction. "
            "Call this before traverse to discover which relations are worth "
            "following. An entity that is not in memory returns an empty list."
        ),
        _object(
            None,
            ['name', 'entity_type'],
            name=_string("The name of the entity to inspect."),
            entity_type=_string("The type of the entity to inspect."),
        ),
    ),
    _tool(
        "recall_graph",
        (
            "Read the agent's whole memory graph. Prefer search_memory or traverse "
            "once the memory is large; this exists to orient at the start of a "
            "session or to audit what has been stored.\n"
            "\n"
            "Always check `truncated` on the result. When it is true the graph did "
            "not fit and entities were dropped, so counting or listing from that "
            "result will be short without any other sign that anything is missing."
        ),
        _object(
            None,
            [],
            limit=_integer(
                "Maximum number of entities to return. Defaults to the maximum the applet "
                "will return in one response, so omitting it asks for as much as can be "
                "sent; pass a smaller number only to ask for less."
            ),
        ),
    ),
]


def memory_tool_specs() -> list[MemoryToolSpec]:
    """The twelve memory tools' definitions."""
    return list(_TOOLS)
