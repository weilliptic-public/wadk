package weiladk

import (
	"context"
	"slices"
	"strings"
	"sync"
)

// TraceStepsMetadataKey is the key, in a served agent's reply, of the trace
// nodes its run made in its caller's trace: {"steps": [TraceNode...]}. An A2A
// reply carries it in the final task status event's metadata (so also in the
// task's metadata); an AgentHTTPHandler reply beside "result". The caller adds
// the nodes to the trace it publishes. Same key and shape as the Java and
// Python SDKs.
const TraceStepsMetadataKey = "weil_trace_steps"

// maxTraceIDLength is the longest node or parent id accepted from a remote
// agent, as the Java and Python SDKs check it.
const maxTraceIDLength = 200

// traceSteps is a list of trace nodes kept in memory, each node once, in the
// order added.
type traceSteps struct {
	mu    sync.Mutex
	nodes []TraceNode
	ids   map[string]struct{}
}

// add appends the nodes not already in the list and returns how many.
func (s *traceSteps) add(nodes ...TraceNode) int {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.ids == nil {
		s.ids = map[string]struct{}{}
	}
	added := 0
	for _, n := range nodes {
		if _, dup := s.ids[n.ID]; dup {
			continue
		}
		s.ids[n.ID] = struct{}{}
		s.nodes = append(s.nodes, n)
		added++
	}
	return added
}

// listOrNil is list, on a nil list too (no nodes).
func (s *traceSteps) listOrNil() []TraceNode {
	if s == nil {
		return nil
	}
	return s.list()
}

// list returns a copy of the nodes, never nil.
func (s *traceSteps) list() []TraceNode {
	s.mu.Lock()
	defer s.mu.Unlock()
	if len(s.nodes) == 0 {
		return []TraceNode{}
	}
	return slices.Clone(s.nodes)
}

type traceStepsKey struct{}

// withTraceSteps returns ctx carrying a new list for the nodes the runs a
// served request starts make in their caller's trace, to send back with the
// reply.
func withTraceSteps(ctx context.Context) (context.Context, *traceSteps) {
	s := &traceSteps{}
	return context.WithValue(ctx, traceStepsKey{}, s), s
}

func traceStepsFrom(ctx context.Context) *traceSteps {
	if ctx == nil {
		return nil
	}
	s, _ := ctx.Value(traceStepsKey{}).(*traceSteps)
	return s
}

// traceStepsReply is the value of TraceStepsMetadataKey for nodes, or nil
// when there are none. It is made of plain JSON values (maps, slices,
// strings), the only kind A2A metadata accepts.
func traceStepsReply(nodes []TraceNode) map[string]any {
	if len(nodes) == 0 {
		return nil
	}
	reply, _ := jsonValue(map[string]any{"steps": nodes}).(map[string]any)
	return reply
}

// traceStepsTarget is where the nodes a remote call's reply brings back go:
// the trace of the run making the call or, in a method served by
// AgentHTTPHandler outside any ADK run, the nodes it hands back to its own
// caller. Nil when ctx is in no trace.
func traceStepsTarget(ctx context.Context) *traceSteps {
	if ctx == nil {
		return nil
	}
	if inv, ok := ctx.(interface{ InvocationID() string }); ok {
		if v, ok := runTraces.Load(inv.InvocationID()); ok {
			return &v.(*traceRef).run.steps
		}
	}
	if bt := borrowedTraceFrom(ctx); bt != nil {
		return bt.steps
	}
	return nil
}

// addRemoteSteps adds to s the nodes in value, a TraceStepsMetadataKey value
// a remote agent sent back, and returns how many were added. The remote agent
// already sent them to the tracer applet, so nothing is written here; they
// only join the copy kept in memory. Malformed nodes, and nodes already in s,
// are skipped.
func addRemoteSteps(s *traceSteps, value any) int {
	if s == nil {
		return 0
	}
	m, ok := value.(map[string]any)
	if !ok {
		return 0
	}
	list, ok := m["steps"].([]any)
	if !ok {
		return 0
	}
	var nodes []TraceNode
	for _, step := range list {
		if n, ok := validTraceStep(step); ok {
			nodes = append(nodes, n)
		}
	}
	return s.add(nodes...)
}

// validTraceStep reads one node a remote agent sent back: a string id and
// event type, string content, and a parent id that is absent, null or a
// string; ids non-blank and at most maxTraceIDLength long.
func validTraceStep(step any) (TraceNode, bool) {
	m, ok := step.(map[string]any)
	if !ok {
		return TraceNode{}, false
	}
	id, ok := m["id"].(string)
	if !ok || !validTraceID(id) {
		return TraceNode{}, false
	}
	eventType, ok := m["event_type"].(string)
	if !ok || strings.TrimSpace(eventType) == "" {
		return TraceNode{}, false
	}
	content, ok := m["content"].(string)
	if !ok {
		return TraceNode{}, false
	}
	n := TraceNode{ID: id, EventType: eventType, Content: content}
	switch p := m["parent_id"].(type) {
	case nil:
	case string:
		if !validTraceID(p) {
			return TraceNode{}, false
		}
		n.ParentID = &p
	default:
		return TraceNode{}, false
	}
	return n, true
}

func validTraceID(id string) bool {
	return strings.TrimSpace(id) != "" && len(id) <= maxTraceIDLength
}
