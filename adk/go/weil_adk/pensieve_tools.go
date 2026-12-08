package weiladk

// The Pensieve graph-memory tools, as the applet declares them: each tool's
// name, description and parameters (JSON Schema, without agent_id), in the
// applet's order. PensieveTools (pensieve.go) builds the model's tools from
// this list and nothing else.
//
// The source of truth is the applet itself: mcp-vault
// rust/pensieve/pensieve.widl, from which widl_and_update_tools.sh generates
// src/tools.rs, the list its tools method serves. When that changes, change
// this file to match; pensieve_test.go compares the two when tools.rs is at
// hand.

// memoryToolDef is one applet method as the model is shown it.
type memoryToolDef struct {
	name        string
	description string
	params      jsonSchema // agent_id left out: the SDK fills it in
}

// jsonSchema is a JSON Schema node, as a tool's parameters are declared to
// the model.
type jsonSchema = map[string]any

// memField is one property of an object schema.
type memField struct {
	name     string
	schema   jsonSchema
	required bool
}

func need(name string, s jsonSchema) memField  { return memField{name, s, true} }
func maybe(name string, s jsonSchema) memField { return memField{name, s, false} }

func memString(description string) jsonSchema {
	return jsonSchema{"type": "string", "description": description}
}

func memInt(description string) jsonSchema {
	return jsonSchema{"type": "integer", "description": description}
}

// memTexts is a list of strings. The applet leaves some lists (an entity's
// observations) untyped; they hold text, and model APIs need an item type.
func memTexts(description string) jsonSchema {
	return memList(description, jsonSchema{"type": "string"})
}

func memList(description string, items jsonSchema) jsonSchema {
	return jsonSchema{"type": "array", "description": description, "items": items}
}

func memObject(description string, fields ...memField) jsonSchema {
	s := memParams(fields...)
	s["description"] = description
	return s
}

// memParams is a tool's parameter object.
func memParams(fields ...memField) jsonSchema {
	props := jsonSchema{}
	var required []string
	for _, f := range fields {
		props[f.name] = f.schema
		if f.required {
			required = append(required, f.name)
		}
	}
	s := jsonSchema{"type": "object", "properties": props}
	if len(required) > 0 {
		s["required"] = required
	}
	return s
}

// memoryToolDefs is the Pensieve applet's tool list (its tools method, from
// mcp-vault rust/pensieve/src/tools.rs) without agent_id. Each call builds
// it anew, so no two tool sets share a schema. Keep it in step with the
// applet: pensieve_test.go compares it with tools.rs when that is at hand.
func memoryToolDefs() []memoryToolDef {
	return []memoryToolDef{
		{
			name: "remember_entity",
			description: `Write one entity into the agent's memory, creating it if it is new. An
entity with the same name and type that already exists keeps its
existing observations, gains the new ones, and takes the name and type
as written now. A different type makes a different entity. Write
entities before relating them: a relation may only connect entities that
already exist.`,
			params: memParams(
				need("name", memString(`The name of the entity, like "Olive Garden" or "self". Use "self" for
facts about the agent or the user it is acting for.`)),
				need("entity_type", memString(`The category of the entity, like "person", "restaurant", "company",
"project" or "preference". Use a short, reusable noun, and the same
one every time for the same kind of thing: it is part of what
identifies the entity. Use "person" for "self".`)),
				need("observations", memTexts(`Properties that belong to this entity alone and name nothing else,
like "closes at 10pm on Sundays" or "vegetarian". Keep each atomic so
it can be removed independently.

Do NOT put another thing in here. If a fact names a city, a cuisine,
a company, a person, a product or any other thing that further facts
could attach to, that thing is its own entity joined by a relation —
never an observation. "located in Palo Alto" is wrong: create a
"Palo Alto" entity and a located_in relation instead, so that "what
else do I know in Palo Alto" stays answerable. An observation is
invisible to search by relationship and cannot be traversed.`)),
			),
		},
		{
			name: "remember_relation",
			description: `Connect two existing entities with a directed relation. Writing a
relation that already exists is a no-op that returns the original.`,
			params: memParams(
				need("source", memString(`The name of the entity the relation starts at, like "self".`)),
				need("source_type", memString(`The TYPE of the entity the relation starts at: the category noun it
was written with, like "person" for "self". Never the verb.`)),
				need("relation", memString(`The predicate, in active voice, like "likes_restaurant" or
"works_at". Reuse predicates across entities so the graph stays
queryable.`)),
				need("target", memString(`The name of the entity the relation points to, like "Olive Garden".`)),
				need("target_type", memString(`The TYPE of the entity the relation points to: the category noun it
was written with, like "restaurant". Never the verb.`)),
			),
		},
		{
			name: "remember_batch",
			description: `Write many entities and relations in one call. Prefer this when storing
everything learned from a conversation at once: entities are written
first, so relations in the same payload may reference them.

Break the input into every distinct thing it names, and join those things
with relations. A sentence usually contains several entities, not one
entity with several observations — "I like Olive Garden, which is in Palo
Alto and serves Italian" is four entities (self, Olive Garden, Palo Alto,
Italian) and three relations. Storing Palo Alto or Italian as text on the
restaurant would make them unsearchable and untraversable.

Include every entity a relation references, including "self". Each
relation names both ends by name and type, exactly as the entities are
written. A relation whose source or target is missing from both memory
and this payload is skipped and reported.

` + "`graph_json`" + ` is an object with two arrays, sent as plain JSON — not as
a string:
{
"entities": [
{"name": "self", "entity_type": "person",
"observations": ["vegetarian"]},
{"name": "Olive Garden", "entity_type": "restaurant",
"observations": ["closes at 10pm on Sundays"]},
{"name": "Palo Alto", "entity_type": "city", "observations": []},
{"name": "Italian", "entity_type": "cuisine", "observations": []}
],
"relations": [
{"source": "self", "source_type": "person",
"relation": "likes_restaurant",
"target": "Olive Garden", "target_type": "restaurant"},
{"source": "Olive Garden", "source_type": "restaurant",
"relation": "located_in",
"target": "Palo Alto", "target_type": "city"},
{"source": "Olive Garden", "source_type": "restaurant",
"relation": "serves_cuisine",
"target": "Italian", "target_type": "cuisine"}
]
}

Within one call, every entity and relation is checked on its own: one
that cannot be written is listed in ` + "`skipped`" + ` with the reason, and the
rest are still written.`,
			params: memParams(
				need("graph_json", memObject(`The entities and relations to write, as the object described above.`,
					need("entities", memList(`The entities to write. They are written before the relations, so a
relation may point at an entity introduced here.`,
						memObject(`One entity to write with `+"`remember_batch`"+`.`,
							need("name", memString(`The name of the entity, like "Olive Garden" or "self".`)),
							need("entity_type", memString(`The category of the entity, like "restaurant".`)),
							need("observations", memTexts(`Facts about the entity, one per item, like "closes at 10pm on Sundays".
May be empty.`)),
						))),
					need("relations", memList(`The relations to write. Both ends must be in memory or in `+"`entities`"+`.`,
						memObject(`One relation to write with `+"`remember_batch`"+`: source --relation--> target.
All five fields are required: the two ends each by name AND type, and the
verb in `+"`relation`"+`. For "self likes Olive Garden":
{"source": "self", "source_type": "person", "relation": "likes_restaurant",
"target": "Olive Garden", "target_type": "restaurant"}.`,
							need("source", memString(`The name of the entity the relation starts at, like "self".`)),
							need("source_type", memString(`The TYPE of the entity the relation starts at: the category noun it
was written with, like "person" for "self" or "ai_assistant" for
"assistant". Never the verb — that goes in `+"`relation`"+`.`)),
							need("relation", memString(`The verb (predicate) of the relation, in active voice, like
"likes_restaurant", "works_at" or "recommended". Always required.`)),
							need("target", memString(`The name of the entity the relation points to, like "Olive Garden".`)),
							need("target_type", memString(`The TYPE of the entity the relation points to: the category noun it
was written with, like "restaurant". Never the verb.`)),
						))),
				)),
			),
		},
		{
			name: "add_observations",
			description: `Add observations to an entity that already exists. Observations already
recorded are ignored, so this is safe to call repeatedly.`,
			params: memParams(
				need("entity", memString(`The name of the entity to add observations to.`)),
				need("entity_type", memString(`The type of that entity, as it was written.`)),
				need("observations", memTexts(`The observations to add.`)),
			),
		},
		{
			name: "forget_observations",
			description: `Remove specific observations from an entity, leaving the entity and its
relations in place. Observations that are not present are ignored. Use
this when a fact is superseded rather than deleting the whole entity.`,
			params: memParams(
				need("entity", memString(`The name of the entity to remove observations from.`)),
				need("entity_type", memString(`The type of that entity, as it was written.`)),
				need("observations", memTexts(`The observation texts to remove, as they are stored. Case, spacing
and punctuation at the end do not matter; every other character
does ("-5" is not "5").`)),
			),
		},
		{
			name:        "forget_entities",
			description: `Delete entities and every relation touching them, in either direction.`,
			params: memParams(
				need("entities", memList(`The entities to delete, each by name and type.`,
					memObject(`One entity, named by its name and type.`,
						need("name", memString(`The name of the entity, like "Olive Garden".`)),
						need("entity_type", memString(`The type of the entity, like "restaurant".`)),
					))),
			),
		},
		{
			name: "forget_relation",
			description: `Delete one relation, leaving both endpoint entities in place. Returns
false when the relation was not in memory to begin with.`,
			params: memParams(
				need("source", memString(`The name of the entity the relation starts at.`)),
				need("source_type", memString(`The type of the entity the relation starts at.`)),
				need("relation", memString(`The predicate to remove, like "likes_restaurant".`)),
				need("target", memString(`The name of the entity the relation points to.`)),
				need("target_type", memString(`The type of the entity the relation points to.`)),
			),
		},
		{
			name: "recall_entity",
			description: `Read one entity together with every relation that touches it. This is the
cheapest way to answer "what do I know about X".

The relations name neighbouring entities but do not include their
contents. If the answer lives on a neighbour — the city a restaurant is
in, the company a person works at — follow the relation with another
recall_entity on that target, or use traverse. An entity whose own
observations don't mention the detail has NOT settled the question:
check its relations before reporting anything as unknown.`,
			params: memParams(
				need("name", memString(`The name of the entity to read.`)),
				need("entity_type", memString(`The type of the entity to read. If unsure, find the entity with
search_memory first: its results show each entity's type.`)),
			),
		},
		{
			name: "search_memory",
			description: `Find entities whose name, type or observations contain the given text,
together with the relations running between the matches. Matching is
case-insensitive substring matching, not semantic search, so search for
short distinctive words.

This matches text only. A fact stored as a relation — which city a
restaurant is in, which cuisine it serves — contains none of the query
text and will not be found here. Use this to locate a starting entity,
then traverse from it; do not conclude a fact is missing because this
call didn't surface it.`,
			params: memParams(
				need("text", memString(`The text to look for, like "restaurant" or "olive".`)),
				maybe("limit", memInt(`Maximum number of entities to return. Defaults to 50, so a broad
search over a large memory will be truncated — check `+"`truncated`"+` on
the result and raise this, or search for something more specific.`)),
			),
		},
		{
			name: "traverse",
			description: `Walk the graph outward from one entity and return everything reachable
within ` + "`depth`" + ` hops, with the relations connecting them.

Reach for this first whenever a question spans two things rather than
asking about one — "which city is the restaurant I like in", "what
cuisine does my friend's favourite place serve", "which company does the
person I met work for". Each "X of Y of Z" in the question is one hop,
and a single recall_entity or search_memory cannot cross them. Starting
from "self" (type "person") with depth 2 or 3 answers most questions
about the user.

If the start entity is not in memory, the result is empty rather than an
error. An empty result from "self" means nothing has been stored about
the user yet: that is normal for a new user, so answer without it and do
not retry or report a problem.`,
			params: memParams(
				need("start", memString(`The name of the entity to start walking from.`)),
				need("start_type", memString(`The type of the entity to start walking from, like "person" for
"self".`)),
				maybe("relation", memString(`Only follow this predicate, like "works_at". Omit to follow every
predicate.`)),
				maybe("direction", memString(`"out" to follow relations forward from the start entity, "in" to
follow them backward, "both" to ignore direction. Defaults to "out".`)),
				maybe("depth", memInt(`How many hops to walk, from 1 to 5. Defaults to 2.`)),
			),
		},
		{
			name: "list_relation_types",
			description: `List the distinct predicates recorded on an entity, in either direction.
Call this before traverse to discover which relations are worth
following. An entity that is not in memory returns an empty list.`,
			params: memParams(
				need("name", memString(`The name of the entity to inspect.`)),
				need("entity_type", memString(`The type of the entity to inspect.`)),
			),
		},
		{
			name: "recall_graph",
			description: `Read the agent's whole memory graph. Prefer search_memory or traverse
once the memory is large; this exists to orient at the start of a session
or to audit what has been stored.

Always check ` + "`truncated`" + ` on the result. When it is true the graph did not
fit and entities were dropped, so counting or listing from that result
will be short without any other sign that anything is missing.`,
			params: memParams(
				maybe("limit", memInt(`Maximum number of entities to return. Defaults to the maximum the
applet will return in one response, so omitting it asks for as much
as can be sent; pass a smaller number only to ask for less.`)),
			),
		},
	}
}
