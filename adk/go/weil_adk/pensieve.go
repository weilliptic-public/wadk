package weiladk

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"

	"google.golang.org/adk/v2/agent"
	"google.golang.org/adk/v2/model"
	"google.golang.org/adk/v2/tool"
	"google.golang.org/adk/v2/tool/toolutils"
	"google.golang.org/genai"
)

const memoryToolsetName = "weil_memory"

const memoryStartupWait = 5 * time.Second

func PensieveTools() tool.Toolset {
	return newMemoryToolset(identityMemory, os.Stderr)
}

type memoryCaller interface {
	Call(ctx context.Context, method string, args map[string]any) (any, error)
}

type memoryLister interface {
	Tools(ctx context.Context) (json.RawMessage, error)
}

type memoryBackend interface {
	memoryCaller
	memoryLister
}

type memoryResolver func(ctx context.Context) (memoryBackend, string, error)

func identityMemory(ctx context.Context) (memoryBackend, string, error) {
	id := IdentityOf(ctx)
	if id == nil {
		return nil, "", ErrNoIdentity
	}
	return id.client.Pensieve(), id.Address(), nil
}

type memoryToolset struct {
	resolve memoryResolver
	warn    io.Writer

	mu    sync.Mutex
	tools []tool.Tool
}

func newMemoryToolset(resolve memoryResolver, warn io.Writer) *memoryToolset {
	return &memoryToolset{resolve: resolve, warn: warn}
}

func (s *memoryToolset) Name() string { return memoryToolsetName }

func (s *memoryToolset) prefetch(lister memoryLister, wait time.Duration) {
	done := make(chan struct{})
	go func() {
		defer close(done)
		raw, err := lister.Tools(context.Background())
		if err == nil {
			var tools []tool.Tool
			if tools, err = buildMemoryTools(raw, s.resolve); err == nil {
				s.mu.Lock()
				if s.tools == nil {
					s.tools = tools
				}
				s.mu.Unlock()
				return
			}
		}
		if s.warn != nil {
			fmt.Fprintf(s.warn, "[weil] memory tools not loaded at startup (%v); retrying on first use\n", err)
		}
	}()
	select {
	case <-done:
	case <-time.After(wait):
		if s.warn != nil {
			fmt.Fprintln(s.warn, "[weil] memory tools still loading after startup wait; continuing")
		}
	}
}

func prefetchMemoryTools(id *Identity, toolsets []tool.Toolset) {
	if id == nil {
		return
	}
	for _, ts := range toolsets {
		if m, ok := ts.(*memoryToolset); ok {
			m.prefetch(id.client.Pensieve(), memoryStartupWait)
		}
	}
}

func (s *memoryToolset) Tools(ctx agent.ReadonlyContext) ([]tool.Tool, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.tools != nil {
		return s.tools, nil
	}
	tools, err := s.load(ctx)
	if err != nil {
		if s.warn != nil {
			fmt.Fprintf(s.warn, "[weil] memory tools unavailable for this turn: the Pensieve applet's tool list could not be read (%v)\n", err)
		}
		return []tool.Tool{}, nil
	}
	s.tools = tools
	return tools, nil
}

func (s *memoryToolset) load(ctx context.Context) ([]tool.Tool, error) {
	memory, _, err := s.resolve(ctx)
	if err != nil {
		return nil, err
	}
	raw, err := memory.Tools(ctx)
	if err != nil {
		return nil, err
	}
	return buildMemoryTools(raw, s.resolve)
}

func buildMemoryTools(list []byte, resolve memoryResolver) ([]tool.Tool, error) {
	var entries []map[string]any
	if err := json.Unmarshal(list, &entries); err != nil {
		return nil, fmt.Errorf("a memory tool list is a JSON array of tools: %w", err)
	}
	var tools []tool.Tool
	seen := map[string]bool{}
	for _, entry := range entries {
		fn := entry
		if f, ok := entry["function"].(map[string]any); ok {
			fn = f
		}
		name, _ := fn["name"].(string)
		if name == "" || seen[name] {
			continue
		}
		seen[name] = true
		description, _ := fn["description"].(string)
		params := declaredParameters(fn["parameters"])
		tools = append(tools, &memoryTool{
			name: name,
			decl: &genai.FunctionDeclaration{
				Name:                 name,
				Description:          strings.TrimSpace(description),
				ParametersJsonSchema: params,
			},
			params:  params,
			resolve: resolve,
		})
	}
	if len(tools) == 0 {
		return nil, errors.New("the memory tool list names no tools")
	}
	return tools, nil
}

func declaredParameters(v any) map[string]any {
	in, ok := v.(map[string]any)
	if !ok {
		return map[string]any{"type": "object", "properties": map[string]any{}}
	}
	params := cleanSchema(in)
	if _, ok := params["type"]; !ok {
		params["type"] = "object"
	}
	if props, ok := params["properties"].(map[string]any); ok {
		delete(props, "agent_id")
	} else {
		params["properties"] = map[string]any{}
	}
	if req, ok := params["required"].([]any); ok {
		kept := make([]any, 0, len(req))
		for _, r := range req {
			if r != "agent_id" {
				kept = append(kept, r)
			}
		}
		params["required"] = kept
	}
	return params
}

func cleanSchema(s map[string]any) map[string]any {
	out := make(map[string]any, len(s)+1)
	for k, v := range s {
		switch k {
		case "description":
			if d, ok := v.(string); ok {
				v = strings.TrimSpace(d)
			}
		case "properties":
			if props, ok := v.(map[string]any); ok {
				cp := make(map[string]any, len(props))
				for name, p := range props {
					if ps, ok := p.(map[string]any); ok {
						p = cleanSchema(ps)
					}
					cp[name] = p
				}
				v = cp
			}
		case "items":
			if is, ok := v.(map[string]any); ok {
				v = cleanSchema(is)
			}
		}
		out[k] = v
	}
	if schemaType(out) == "array" {
		if _, ok := out["items"].(map[string]any); !ok {
			out["items"] = map[string]any{"type": "string"}
		}
	}
	return out
}

func schemaType(s map[string]any) string {
	switch t := s["type"].(type) {
	case string:
		return t
	case []any:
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

type memoryTool struct {
	name    string
	decl    *genai.FunctionDeclaration
	params  map[string]any
	resolve memoryResolver
}

func (t *memoryTool) Name() string        { return t.name }
func (t *memoryTool) Description() string { return t.decl.Description }
func (t *memoryTool) IsLongRunning() bool { return false }

func (t *memoryTool) Declaration() *genai.FunctionDeclaration {
	d := *t.decl
	return &d
}

func (t *memoryTool) ProcessRequest(_ agent.Context, req *model.LLMRequest) error {
	return toolutils.PackTool(req, t)
}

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
