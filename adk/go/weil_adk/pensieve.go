package weiladk

import (
	"context"
	"encoding/json"
	"fmt"
	"math"
	"strconv"
	"strings"

	"google.golang.org/adk/v2/agent"
	"google.golang.org/adk/v2/model"
	"google.golang.org/adk/v2/tool"
	"google.golang.org/adk/v2/tool/toolutils"
	"google.golang.org/genai"
)

// PensieveTools returns ADK tools over the Pensieve graph-memory applet
// (pensieve::weil), scoped to the calling agent's wallet: each agent reads
// and writes only its own memory.
//
//	weiladk.NewLLMAgent(id, llmagent.Config{..., Tools: append(tools, weiladk.PensieveTools()...)})
//
// The tools are remember_entity, remember_relation, remember_batch,
// add_observations, forget_observations, forget_entities, forget_relation,
// recall_entity, search_memory, traverse, list_relation_types and
// recall_graph, declared in pensieve_tools.go (memoryToolDefs) with the names, descriptions
// and parameters of the applet's own tool list. An entity is named by its
// name and its type, so every tool that points at one takes both.
//
// A call goes to the applet method of the same name with the model's
// arguments as they are, after light repair: an object or list sent as JSON
// text is parsed, a single value where a list is declared is wrapped, an
// integer sent as text is converted. agent_id is not a parameter the model
// sees; it is filled in with the calling agent's wallet address, so the
// model cannot reach another agent's memory. An applet error reaches the
// model as the tool's error ({"error": ...}), so it can explain or correct
// its call.
func PensieveTools() []tool.Tool {
	resolve := identityMemory
	defs := memoryToolDefs()
	out := make([]tool.Tool, 0, len(defs))
	for _, d := range defs {
		out = append(out, newMemoryTool(d, resolve))
	}
	return out
}

// memoryCaller is where a memory tool's call goes: an applet method by
// name, with its arguments (client.Pensieve.Call).
type memoryCaller interface {
	Call(ctx context.Context, method string, args map[string]any) (any, error)
}

// memoryResolver gives, for one call, the memory it goes to and the agent
// id it carries.
type memoryResolver func(ctx agent.Context) (memoryCaller, string, error)

// identityMemory is the calling agent's own memory, on pensieve::weil.
func identityMemory(ctx agent.Context) (memoryCaller, string, error) {
	id := IdentityOf(ctx)
	if id == nil {
		return nil, "", ErrNoIdentity
	}
	return id.client.Pensieve(), id.Address(), nil
}

// memoryTool is one memory method, declared as the applet declares it and
// called with the model's arguments as they are.
type memoryTool struct {
	name    string
	decl    *genai.FunctionDeclaration
	params  jsonSchema
	resolve memoryResolver
}

func newMemoryTool(d memoryToolDef, resolve memoryResolver) *memoryTool {
	return &memoryTool{
		name: d.name,
		decl: &genai.FunctionDeclaration{
			Name:                 d.name,
			Description:          d.description,
			ParametersJsonSchema: d.params,
		},
		params:  d.params,
		resolve: resolve,
	}
}

func (t *memoryTool) Name() string        { return t.name }
func (t *memoryTool) Description() string { return t.decl.Description }
func (t *memoryTool) IsLongRunning() bool { return false }

// Declaration is the method's declaration, agent_id left out.
func (t *memoryTool) Declaration() *genai.FunctionDeclaration {
	d := *t.decl
	return &d
}

// ProcessRequest packs the tool's declaration into the model request.
func (t *memoryTool) ProcessRequest(_ agent.Context, req *model.LLMRequest) error {
	return toolutils.PackTool(req, t)
}

// Run calls the applet method with the model's arguments, each brought to
// its declared shape, and the calling agent's wallet as agent_id. An object
// result reaches the model as it is, anything else as {"result": ...}; an
// error reaches it as {"error": ...}, by ADK.
func (t *memoryTool) Run(ctx agent.Context, args any) (map[string]any, error) {
	var in map[string]any
	if args != nil {
		m, ok := args.(map[string]any)
		if !ok {
			return nil, fmt.Errorf("memory tool %s expects map[string]any arguments, got %T", t.name, args)
		}
		in = m
	}
	memory, agentID, err := t.resolve(ctx)
	if err != nil {
		return nil, err
	}
	sent := memoryArgs(in, t.params)
	sent["agent_id"] = agentID
	out, err := memory.Call(ctx, t.name, sent)
	if err != nil {
		return nil, err
	}
	out = reparseJSON(out)
	if m, ok := out.(map[string]any); ok {
		return m, nil
	}
	return map[string]any{"result": out}, nil
}

// schemaType is the JSON type a schema node declares, or "" if none.
func schemaType(s map[string]any) string {
	switch t := s["type"].(type) {
	case string:
		return t
	case []any: // ["integer", "null"]
		for _, x := range t {
			if x, ok := x.(string); ok && x != "null" {
				return x
			}
		}
	}
	if _, ok := s["properties"]; ok {
		return "object"
	}
	if _, ok := s["items"]; ok {
		return "array"
	}
	return ""
}

// memoryArgs is the model's arguments, each brought to its declared shape;
// undeclared ones pass as they are, and a model-supplied agent_id is
// dropped.
func memoryArgs(args map[string]any, params map[string]any) map[string]any {
	props, _ := params["properties"].(map[string]any)
	out := make(map[string]any, len(args)+1)
	for k, v := range args {
		if k == "agent_id" {
			continue
		}
		schema, _ := props[k].(map[string]any)
		out[k] = coerce(v, schema)
	}
	return out
}

// coerce brings a model's argument to the shape schema declares, where a
// model commonly gets it slightly wrong: an object or list sent as JSON
// text, a single item where a list is declared, an integer sent as text or
// as a whole float. Anything else is passed on untouched for the applet to
// judge.
func coerce(v any, schema map[string]any) any {
	if v == nil || schema == nil {
		return v
	}
	switch schemaType(schema) {
	case "object":
		if s, ok := v.(string); ok && strings.HasPrefix(strings.TrimSpace(s), "{") {
			if parsed, ok := parseJSONText(s); ok {
				v = parsed
			}
		}
		props, _ := schema["properties"].(map[string]any)
		if m, ok := v.(map[string]any); ok && props != nil {
			out := make(map[string]any, len(m))
			for k, x := range m {
				ps, _ := props[k].(map[string]any)
				out[k] = coerce(x, ps)
			}
			return out
		}
		return v
	case "array":
		if s, ok := v.(string); ok && strings.HasPrefix(strings.TrimSpace(s), "[") {
			if parsed, ok := parseJSONText(s); ok {
				v = parsed
			}
		}
		items, ok := v.([]any)
		if !ok {
			items = []any{v}
		}
		itemSchema, _ := schema["items"].(map[string]any)
		out := make([]any, 0, len(items))
		for _, item := range items {
			if item != nil {
				out = append(out, coerce(item, itemSchema))
			}
		}
		return out
	case "integer":
		switch n := v.(type) {
		case float64:
			if n == math.Trunc(n) && !math.IsInf(n, 0) {
				return int64(n)
			}
		case json.Number:
			if i, err := n.Int64(); err == nil {
				return i
			}
		case string:
			s := strings.TrimSpace(n)
			if i, err := strconv.ParseInt(s, 10, 64); err == nil {
				return i
			}
			if f, err := strconv.ParseFloat(s, 64); err == nil && f == math.Trunc(f) && !math.IsInf(f, 0) {
				return int64(f)
			}
		}
		return v
	case "string":
		switch x := v.(type) {
		case float64:
			return strconv.FormatFloat(x, 'f', -1, 64)
		case bool:
			return strconv.FormatBool(x)
		case json.Number:
			return x.String()
		}
		return v
	}
	return v
}

func parseJSONText(s string) (any, bool) {
	var out any
	if err := json.Unmarshal([]byte(s), &out); err != nil {
		return nil, false
	}
	return out, true
}

// reparseJSON decodes a result the applet returned as JSON text.
func reparseJSON(v any) any {
	s, ok := v.(string)
	if !ok {
		return v
	}
	if t := strings.TrimSpace(s); strings.HasPrefix(t, "{") || strings.HasPrefix(t, "[") {
		if parsed, ok := parseJSONText(t); ok {
			return parsed
		}
	}
	return v
}
