package weiladk

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/google/uuid"
	"github.com/weilliptic-public/wadk/adk/go/weil_wallet/client"
	"google.golang.org/adk/v2/model"
	"google.golang.org/genai"
)

// ErrTraceNeedsOrg is reported when a run's trace cannot be published because
// its identity is linked to no org and TraceConfig.Publisher is unset.
var ErrTraceNeedsOrg = errors.New("weiladk: tool tracing requires a wallet linked to an organization")

// DefaultTraceTopic is the publisher topic finished traces go to.
const DefaultTraceTopic = "audits"

// Tracer is the systemic tracer applet ("weilchain::weil").
var Tracer = Systemic("weilchain")

// TraceConfig configures WithTracing. Zero values pick the defaults.
type TraceConfig struct {
	// Applet keeping the traces. Default Tracer ("weilchain::weil").
	Applet Applet
	// Publisher receiving each finished trace. Default the publisher of the
	// org the run's identity acts under ("publisher::<org>"), as the Python
	// SDK does; for an identity with no org the trace is then kept but not
	// published, and ErrTraceNeedsOrg is reported.
	Publisher Applet
	// Topic finished traces are published to. Default DefaultTraceTopic.
	Topic string
	// When, if set, filters the tool calls recorded.
	When func(ev *Event) bool
	// Deprecated: unused. The end of a run publishes the trace it kept in
	// memory, and no longer reads it back with get_trace.
	SettleTimeout time.Duration
}

// WithTracing records each run as one trace on the tracer applet, as the
// Python SDK's weil_ai tracer does:
//
//   - when the run starts, add_trace(trace_id, root, []), where root is the
//     user's message;
//   - after each tool call, build_trace(trace_id, event), where event is a
//     TraceNode of type "tool_call" whose content is the JSON {"args",
//     "result", "tool"}, with the result the model receives;
//   - when the run ends, embed_trace(trace_id), which returns the embedding of
//     each chunk of the trace's text, and index_trace(trace_id, vectors) with
//     what it returned; then the trace the run kept in memory as it sent its nodes, {"trace_id", "root", "trace": [nodes]},
//     is published to Topic, with no get_trace to read it back.
//
// The nodes form a graph, as in the Python SDK: each tool call's parent is
// the node recorded last on its ADK branch, so calls made one after another
// form a chain, and calls the model asked for together (in one response) are
// siblings under the same parent. The args of a call carry
// "_weil": {"framework": "adk", "tool_call_id": <ADK function call ID>}.
// A sub-agent run as a tool (NewAgentTool) adds a "subtrace" node, content
// {"root": its request}, under the tool call's node, and its own tool calls
// are recorded beneath it, in the calling run's trace.
//
// Remote agents join the trace too (Python's mixed traces): NewA2A and
// RemoteAgent.Call sign the run's trace context (TraceContextOf) into each
// request, and a traced run serving it (SecureA2A, AgentHTTPHandler) adds a
// "subtrace" node {"root": request} under the caller's node and records its
// tool calls beneath it, in the caller's trace, which only the caller
// creates, indexes and publishes. The served run hands its nodes back with
// its reply (TraceStepsMetadataKey), and the caller adds them to the copy it
// publishes, so that copy holds every agent's nodes, however deep.
//
// Every call is signed by the identity resolved for the run's root agent (or
// the fallback identity) when the run starts. add_trace and build_trace are
// submitted without waiting for them to run, queued on the plugin's
// dispatcher in order, so the agent never waits on them; the end of the run
// waits for the trace to be published. Failures go to the error handler (see
// WithErrorHandler) and never fail the run. If add_trace fails, nothing more
// is recorded for that run.
//
// Tool calls made inside a stock agenttool sub-agent are not seen: ADK runs
// that agent in a runner of its own, without this plugin (use NewAgentTool).
func WithTracing(cfg TraceConfig) PluginOption {
	if cfg.Topic == "" {
		cfg.Topic = DefaultTraceTopic
	}
	if cfg.Applet.IsZero() {
		cfg.Applet = Tracer
	}
	return func(o *pluginOptions) { o.tracing = &cfg }
}

// traceRun is one run's trace.
type traceRun struct {
	id        string
	root      string
	identity  *Identity
	tracer    Applet
	publisher Applet
	// broken is set once add_trace fails; later calls are skipped.
	broken atomic.Bool
	// steps is every node of the trace, in the order made: this run's own,
	// and those remote agents sent back with their replies. It is what the
	// run publishes, or, for a served run, hands back to its caller.
	steps traceSteps

	mu sync.Mutex
	// tips is the last node recorded on each ADK branch, keyed by the
	// recording run's branch prefix (see traceRef) and the branch.
	tips map[string]string
	// slots holds the node planned for each tool call the model asked for,
	// by function call ID, until the call is recorded.
	slots map[string]traceSlot
}

// traceRef is how a run records into a trace: its own (prefix ""), or, for
// a sub-agent run as a tool, the calling run's, with its branches kept apart
// under a prefix of their own.
type traceRef struct {
	t      *tracer
	run    *traceRun
	prefix string
	sub    bool
	// attached is set for a run serving a remote call that carried the
	// caller's trace context (see beginAttached): sub is set too.
	attached bool
	// sink, for an attached run, collects its nodes for the reply to the
	// caller (nil when the server does not send them back).
	sink *traceSteps
}

// traceSlot is a tool call's node: its ID and its parent's ("" for none).
type traceSlot struct{ id, parent string }

// tipLocked returns the last node recorded on branch or, for a branch with
// none yet, on the nearest enclosing branch ("a.b" encloses "a.b.c").
func (r *traceRun) tipLocked(prefix, branch string) string {
	for b := branch; ; {
		if tip, ok := r.tips[prefix+b]; ok {
			return tip
		}
		if b == "" {
			return ""
		}
		i := strings.LastIndex(b, ".")
		if i < 0 {
			b = ""
		} else {
			b = b[:i]
		}
	}
}

// tracer keeps the traces of the runs in flight, by invocation ID.
type tracer struct {
	cfg  *TraceConfig
	p    *weilPlugin
	runs sync.Map // invocation ID -> *traceRef
}

// runTraces holds how each traced run in flight records, by invocation ID,
// for the audit records written during the run and the trace context of the
// remote calls it makes.
var runTraces sync.Map // invocation ID → *traceRef

// traceIDOf returns the ID of the trace the run invocationID records into,
// or "" if it is not traced.
func traceIDOf(invocationID string) string {
	if v, ok := runTraces.Load(invocationID); ok {
		return v.(*traceRef).run.id
	}
	return ""
}

// TraceContextOf returns the trace context a remote call made from ctx
// carries — Python's current_trace_context(): the trace of the run ctx
// belongs to, and the node the callee's events go under (the tool call
// making the call, else the last node on ctx's branch). It is the context
// ctx already carries (client.WithTraceContext), if any; in a method served
// by AgentHTTPHandler outside any ADK run, the trace the method borrowed
// from its caller; nil when ctx is in no trace.
//
// NewA2A and RemoteAgent.Call sign it into their requests. For other calls
// to Weil agents, pass client.WithTraceContext(ctx, weiladk.TraceContextOf(ctx))
// to the signing client.
func TraceContextOf(ctx context.Context) *client.TraceContext {
	if ctx == nil {
		return nil
	}
	if tc := client.TraceContextFrom(ctx); tc != nil {
		return tc
	}
	var v any
	if inv, ok := ctx.(interface{ InvocationID() string }); ok {
		v, ok = runTraces.Load(inv.InvocationID())
	}
	if v == nil {
		// A method served by AgentHTTPHandler, outside any ADK run: the
		// trace it borrowed, under the event it recorded last.
		if bt := borrowedTraceFrom(ctx); bt != nil {
			return bt.context()
		}
		return nil
	}
	ref := v.(*traceRef)
	branch, functionCallID := "", ""
	if b, ok := ctx.(interface{ Branch() string }); ok {
		branch = b.Branch()
	}
	if f, ok := ctx.(interface{ FunctionCallID() string }); ok {
		functionCallID = f.FunctionCallID()
	}
	run := ref.run
	run.mu.Lock()
	defer run.mu.Unlock()
	parent := ""
	if slot, ok := run.slots[functionCallID]; ok && functionCallID != "" {
		parent = slot.id
	} else {
		parent = run.tipLocked(ref.prefix, branch)
	}
	return &client.TraceContext{TraceID: run.id, ParentID: parent}
}

// contextWithTrace returns ctx carrying TraceContextOf(ctx), once the calls
// recorded so far in that trace have been submitted (at most
// traceSyncTimeout), so the callee's events land after the nodes they hang
// under.
func contextWithTrace(ctx context.Context) context.Context {
	tc := TraceContextOf(ctx)
	if tc == nil {
		return ctx
	}
	if inv, ok := ctx.(interface{ InvocationID() string }); ok {
		if v, ok := runTraces.Load(inv.InvocationID()); ok {
			v.(*traceRef).sync(ctx)
		}
	}
	return client.WithTraceContext(ctx, tc)
}

// traceSyncTimeout bounds how long a remote call waits for its trace's
// queued calls to be submitted.
const traceSyncTimeout = 10 * time.Second

// sync waits until the calls queued so far on the trace's lane have run, or
// traceSyncTimeout passes.
func (ref *traceRef) sync(ctx context.Context) {
	if ref.t == nil {
		return
	}
	done := make(chan struct{})
	if err := ref.t.p.opts.dispatcher.submitOrdered(ctx, "trace:"+ref.run.id, func(context.Context) error {
		close(done)
		return nil
	}); err != nil {
		return
	}
	select {
	case <-done:
	case <-time.After(traceSyncTimeout):
	case <-ctx.Done():
	}
}

func (t *tracer) report(ev *Event, err error) {
	t.p.opts.onError(ev, "trace", err)
}

func (t *tracer) ref(invocationID string) (*traceRef, bool) {
	v, ok := t.runs.Load(invocationID)
	if !ok {
		return nil, false
	}
	return v.(*traceRef), true
}

// begin starts a trace for the run ev belongs to or, for a sub-agent run as
// a tool of a traced run, a subtrace in that run's trace.
func (t *tracer) begin(ev *Event) {
	if at, ok := ev.Context().Value(agentToolKey{}).(*agentToolRun); ok {
		if parent, ok := t.ref(at.invocationID); ok {
			t.beginSub(ev, at, parent)
			return
		}
	}
	if tc := attachedTraceContext(ev.Context()); tc != nil {
		t.beginAttached(ev, tc)
		return
	}
	id, err := t.p.resolveIdentity(nil, ev)
	if err != nil {
		t.report(ev, err)
		return
	}
	publisher := t.cfg.Publisher
	if publisher.IsZero() {
		if org := id.Org(); org != nil && org.Name != "" {
			publisher = AppletName("publisher::" + org.Name)
		}
	}
	run := &traceRun{id: uuid.NewString(), root: traceRoot(ev.UserContent), identity: id, tracer: t.cfg.Applet,
		publisher: publisher, tips: map[string]string{}, slots: map[string]traceSlot{}}
	ref := &traceRef{t: t, run: run}
	t.runs.Store(ev.InvocationID, ref)
	runTraces.Store(ev.InvocationID, ref)

	args := pyArgs(struct {
		TraceID string   `json:"trace_id"`
		Root    string   `json:"root"`
		Trace   []string `json:"trace"`
	}{run.id, run.root, []string{}})
	t.submit(ev, run, func(ctx context.Context) error {
		if _, err := t.invoke(ctx, run, Call{Applet: run.tracer, Method: "add_trace", Args: args, FireAndForget: true}); err != nil {
			run.broken.Store(true)
			return err
		}
		return nil
	})
}

// beginSub records a sub-agent run (NewAgentTool) into the calling run's
// trace: a "subtrace" node {"agent", "root": request, "wallet"} under the
// tool call's node, the parent of the sub-run's tool calls. A sub-run whose
// request is the calling run's own root adds no node, nor does one whose
// agent is a remote agent: it only forwards the request, and the remote
// agent's run adds the subtrace, on its own server. Either way the sub-run's
// calls go under the tool call's node.
func (t *tracer) beginSub(ev *Event, at *agentToolRun, parent *traceRef) {
	run := parent.run
	root := traceRoot(ev.UserContent)
	ref := &traceRef{t: t, run: run, prefix: uuid.NewString() + ":", sub: true}
	var remote bool
	if ev.InvocationContext != nil {
		remote = isRemoteAgent(ev.InvocationContext.Agent())
	}

	run.mu.Lock()
	slot, ok := run.slots[at.functionCallID]
	if !ok {
		slot = traceSlot{id: uuid.NewString(), parent: run.tipLocked(parent.prefix, at.branch)}
		if at.functionCallID != "" {
			run.slots[at.functionCallID] = slot
		}
	}
	tip := slot.id
	var node *TraceNode
	if root != run.root && !remote {
		n, err := newTraceNode(uuid.NewString(), slot.id, "subtrace", t.subtraceContent(ev, root, nil))
		if err != nil {
			run.mu.Unlock()
			t.report(ev, fmt.Errorf("encode subtrace: %w", err))
			return
		}
		node, tip = &n, n.ID
	}
	run.tips[ref.prefix] = tip
	run.mu.Unlock()

	t.runs.Store(ev.InvocationID, ref)
	runTraces.Store(ev.InvocationID, ref)
	if node != nil {
		t.build(ev, run, *node)
	}
}

// beginAttached records a run serving a remote call (SecureA2A,
// AgentHTTPHandler) whose caller signed its trace context into the caller's
// trace, as the Python SDK's attach_trace_context does: a "subtrace" node
// {"agent", "root": request, "wallet"} under the caller's node, the parent of
// the run's tool calls. The run borrows the trace: it never creates, indexes or publishes
// it; the caller's run does.
func (t *tracer) beginAttached(ev *Event, tc *client.TraceContext) {
	id, err := t.p.resolveIdentity(nil, ev)
	if err != nil {
		t.report(ev, err)
		return
	}
	run := &traceRun{id: tc.TraceID, identity: id, tracer: t.cfg.Applet,
		tips: map[string]string{}, slots: map[string]traceSlot{}}
	ref := &traceRef{t: t, run: run, sub: true, attached: true}
	tip := tc.ParentID
	var node *TraceNode
	if root := traceRoot(ev.UserContent); root != "" {
		n, err := newTraceNode(uuid.NewString(), tc.ParentID, "subtrace", t.subtraceContent(ev, root, id))
		if err != nil {
			t.report(ev, fmt.Errorf("encode subtrace: %w", err))
			return
		}
		node, tip = &n, n.ID
	}
	run.tips[""] = tip
	ref.sink = traceStepsFrom(ev.Context())
	t.runs.Store(ev.InvocationID, ref)
	runTraces.Store(ev.InvocationID, ref)
	if node != nil {
		t.build(ev, run, *node)
	}
}

// subtraceContent is a subtrace node's content: the request the run started
// from, and who runs it — the agent's name and the wallet it acts as (id, or
// the identity resolved for ev) — as the Java and Python SDKs record it: the
// tracer applet does not record who wrote a node.
func (t *tracer) subtraceContent(ev *Event, root string, id *Identity) map[string]any {
	content := map[string]any{"root": root}
	if ev.AgentName != "" {
		content["agent"] = ev.AgentName
	}
	if id == nil {
		id, _ = t.p.resolveIdentity(nil, ev)
	}
	if id != nil {
		if wallet := id.Address(); wallet != "" {
			content["wallet"] = wallet
		}
	}
	return content
}

// plan reserves a node for each tool call in a model response, under the
// last node of the response's branch: the calls asked for together become
// siblings, whichever of them runs or finishes first. ADK has assigned the
// calls their IDs by the time the response reaches the plugin.
func (t *tracer) plan(ev *Event, resp *model.LLMResponse) {
	if resp == nil || resp.Content == nil {
		return
	}
	ref, ok := t.ref(ev.InvocationID)
	if !ok {
		return
	}
	run := ref.run
	run.mu.Lock()
	defer run.mu.Unlock()
	parent := run.tipLocked(ref.prefix, ev.Branch)
	for _, p := range resp.Content.Parts {
		if p == nil || p.FunctionCall == nil || p.FunctionCall.ID == "" {
			continue
		}
		if _, ok := run.slots[p.FunctionCall.ID]; !ok {
			run.slots[p.FunctionCall.ID] = traceSlot{id: uuid.NewString(), parent: parent}
		}
	}
}

// place returns the node for the tool call ev reports, planned by plan or,
// for a call it did not see, new under the branch's last node; either way the
// node becomes the branch's last.
func (ref *traceRef) place(ev *Event) traceSlot {
	run := ref.run
	run.mu.Lock()
	defer run.mu.Unlock()
	slot, ok := run.slots[ev.FunctionCallID]
	if ok {
		delete(run.slots, ev.FunctionCallID)
	} else {
		slot = traceSlot{id: uuid.NewString(), parent: run.tipLocked(ref.prefix, ev.Branch)}
	}
	run.tips[ref.prefix+ev.Branch] = slot.id
	return slot
}

// record adds a tool call to the run's trace. result is what the model
// receives for the call.
func (t *tracer) record(ev *Event, result map[string]any) {
	ref, ok := t.ref(ev.InvocationID)
	if !ok {
		return
	}
	run := ref.run
	if t.cfg.When != nil && !t.cfg.When(ev) {
		// Not recorded, but the call's planned node is no longer needed.
		run.mu.Lock()
		delete(run.slots, ev.FunctionCallID)
		run.mu.Unlock()
		return
	}
	slot := ref.place(ev)
	event, err := toolCallNode(slot.id, slot.parent, ev.ToolName(), traceArgs(ev.ToolArgs, ev.FunctionCallID), returnValue(ev, result))
	if err != nil {
		t.report(ev, fmt.Errorf("encode tool call: %w", err))
		return
	}
	t.build(ev, run, event)
}

// build appends event to the run's trace: to the copy kept in memory, and
// with build_trace, submitted without waiting for it to run.
func (t *tracer) build(ev *Event, run *traceRun, event TraceNode) {
	run.steps.add(event)
	args := pyArgs(struct {
		TraceID string    `json:"trace_id"`
		Event   TraceNode `json:"event"`
	}{run.id, event})
	t.submit(ev, run, func(ctx context.Context) error {
		if run.broken.Load() {
			return nil
		}
		_, err := t.invoke(ctx, run, Call{Applet: run.tracer, Method: "build_trace", Args: args, FireAndForget: true})
		return err
	})
}

// finish indexes the run's trace and publishes the copy kept in memory, and
// returns a channel closed once that is done (or has failed). A sub-run's
// subtrace is part of the calling run's trace, which that run finishes. A run
// attached to a remote caller's trace hands its nodes to the reply (its
// sink), and waits for its own calls to be submitted, so they land on the
// tracer applet before its reply lets the caller finish the trace.
func (t *tracer) finish(ev *Event) <-chan struct{} {
	done := make(chan struct{})
	v, ok := t.runs.LoadAndDelete(ev.InvocationID)
	runTraces.Delete(ev.InvocationID)
	if ok && v.(*traceRef).attached {
		ref := v.(*traceRef)
		if ref.sink != nil {
			ref.sink.add(ref.run.steps.list()...)
		}
		go func() {
			defer close(done)
			ref.sync(context.WithoutCancel(ev.Context()))
		}()
		return done
	}
	if !ok || v.(*traceRef).sub {
		close(done)
		return done
	}
	run := v.(*traceRef).run
	topic := t.cfg.Topic
	report := *ev
	report.Identity = run.identity
	if !t.submit(ev, run, func(ctx context.Context) error {
		defer close(done)
		// Indexing failing does not keep the trace from being published. It
		// waits to run, as the publish does: a non-blocking submit can be
		// lost after it is accepted. A trace whose add_trace failed is not
		// on the applet to index, but its copy is still published.
		if !run.broken.Load() {
			if err := t.index(ctx, run); err != nil {
				t.report(&report, err)
			}
		}
		if run.publisher.IsZero() {
			return ErrTraceNeedsOrg
		}
		// The copy kept in memory, encoded as Python's json.dumps of its
		// local_trace_payload, keys in the same order.
		payload, err := client.PythonDumpsValue(localTrace{TraceID: run.id, Root: run.root, Trace: run.steps.list()}, false)
		if err != nil {
			return fmt.Errorf("encode trace: %w", err)
		}
		// Waits for the publish to run. A non-blocking submit only learns that
		// Sentinel took the call: the platform can still drop it before it
		// executes, or the publisher reject it, and nobody would know.
		_, err = t.invoke(ctx, run, Call{Applet: run.publisher, Method: "publish",
			Args: pyArgs(struct {
				Topic   string `json:"topic"`
				Payload string `json:"payload"`
			}{topic, string(payload)})})
		return err
	}) {
		close(done)
	}
	return done
}

// Embedding and indexing a finished trace, while its last writes settle.
const (
	indexAttempts     = 5
	reindexFirstDelay = 200 * time.Millisecond
)

// index makes the run's stored trace searchable. The query that embeds it can
// be answered from state slightly behind the trace's last writes; index_trace
// refuses vectors that miss them, and the trace is then embedded again.
func (t *tracer) index(ctx context.Context, run *traceRun) error {
	delay := reindexFirstDelay
	for attempt := 1; ; attempt++ {
		err := t.indexOnce(ctx, run)
		if err == nil || attempt == indexAttempts || !embeddedTooEarly(err) {
			return err
		}
		select {
		case <-time.After(delay):
		case <-ctx.Done():
			return err
		}
		delay *= 2
	}
}

// embeddedTooEarly reports whether indexing failed only because the trace's
// writes had not landed.
func embeddedTooEarly(err error) bool {
	return strings.Contains(err.Error(), "changed since it was embedded") ||
		strings.Contains(err.Error(), "Trace not found")
}

// indexOnce embeds the trace and stores the vectors. The platform refuses to
// embed text inside a mutation, so embed_trace, a query, returns the vectors
// and index_trace stores them, passed on byte for byte.
func (t *tracer) indexOnce(ctx context.Context, run *traceRun) error {
	res, err := t.invoke(ctx, run, Call{Applet: run.tracer, Method: "embed_trace",
		Args: pyArgs(traceIDArgs{run.id})})
	if err != nil {
		return err
	}
	var vectors []json.RawMessage
	if err := res.Decode(&vectors); err != nil {
		return fmt.Errorf("embed_trace: %w", err)
	}
	if len(vectors) == 0 {
		return nil
	}
	res, err = t.invoke(ctx, run, Call{Applet: run.tracer, Method: "index_trace",
		Args: indexTraceArgs{run.id, vectors}})
	if err != nil {
		return err
	}
	if err := res.Decode(nil); err != nil {
		return fmt.Errorf("index_trace: %w", err)
	}
	return nil
}

// localTrace is the trace a run publishes: its root and every node, as the
// Python SDK's local_trace_payload.
type localTrace struct {
	TraceID string      `json:"trace_id"`
	Root    string      `json:"root"`
	Trace   []TraceNode `json:"trace"`
}

func (t *tracer) invoke(ctx context.Context, run *traceRun, call Call) (*Result, error) {
	// Trace calls are resent until accepted, like audit entries, so a
	// congested platform delays a trace rather than breaking it. Each is
	// safe to resend, as a resend carries the same transaction ID; index_trace
	// also stores each vector under the same id again.
	call.Retry = client.DurableRetry
	return t.p.opts.dispatcher.invoke(ctx, run.identity, call)
}

// submit queues fn on the run's lane, so a trace's calls land in order, and
// reports whether it was queued.
func (t *tracer) submit(ev *Event, run *traceRun, fn func(context.Context) error) bool {
	// Report with a copy: ADK may reuse the hook's payload once it returns.
	report := *ev
	report.Identity = run.identity
	err := t.p.opts.dispatcher.submitOrdered(ev.Context(), "trace:"+run.id, func(ctx context.Context) error {
		if err := fn(ctx); err != nil {
			t.report(&report, err)
			return err
		}
		return nil
	})
	if err != nil {
		t.report(&report, err)
		return false
	}
	return true
}

type traceIDArgs struct {
	TraceID string `json:"trace_id"`
}

type indexTraceArgs struct {
	TraceID string            `json:"trace_id"`
	Vectors []json.RawMessage `json:"vectors"`
}

// pyArgs encodes an applet call's arguments as the Python SDK's
// json.dumps(args) does, keys in the struct's order.
func pyArgs(v any) json.RawMessage {
	b, err := client.PythonDumpsValue(v, false)
	if err != nil {
		b, _ = json.Marshal(v)
	}
	return b
}

// TraceNode is one node of a run's trace graph, the TraceEvent record the
// tracer applet's build_trace takes. Content is the node's JSON payload, as
// a string.
type TraceNode struct {
	ID        string  `json:"id"`
	ParentID  *string `json:"parent_id"`
	EventType string  `json:"event_type"`
	Content   string  `json:"content"`
}

// ToolCallNode is the "tool_call" TraceNode for one tool call: id, its
// parent's ID ("" for a root node), and content TraceEvent(tool, args,
// result).
func ToolCallNode(id, parent, tool string, args, result map[string]any) (TraceNode, error) {
	return toolCallNode(id, parent, tool, args, result)
}

func toolCallNode(id, parent, tool string, args map[string]any, result any) (TraceNode, error) {
	return newTraceNode(id, parent, "tool_call", map[string]any{"tool": tool, "args": args, "result": result})
}

// newTraceNode is the TraceNode of type eventType whose content is the JSON of
// content, keys sorted, as the Python SDK stores it.
func newTraceNode(id, parent, eventType string, content any) (TraceNode, error) {
	b, err := client.PythonDumpsValue(content, true)
	if err != nil {
		return TraceNode{}, err
	}
	n := TraceNode{ID: id, EventType: eventType, Content: string(b)}
	if parent != "" {
		n.ParentID = &parent
	}
	return n, nil
}

// returnValue is what the tool returned, as Python's after-tool callback
// receives it: ADK-Go hands a function tool's non-object result to the model
// as {"result": v} (as Python's ADK does after the callbacks), so a tool
// declaring a non-object response is unwrapped back to v.
func returnValue(ev *Event, result map[string]any) any {
	v, ok := result["result"]
	if !ok || len(result) != 1 || ev.Tool == nil {
		return result
	}
	d, ok := ev.Tool.(interface {
		Declaration() *genai.FunctionDeclaration
	})
	if !ok {
		return result
	}
	decl := d.Declaration()
	if decl == nil || decl.ResponseJsonSchema == nil {
		return result
	}
	raw, err := json.Marshal(decl.ResponseJsonSchema)
	if err != nil {
		return result
	}
	var schema struct {
		Type any `json:"type"`
	}
	if json.Unmarshal(raw, &schema) != nil || schema.Type == nil || schema.Type == "object" {
		return result
	}
	return v
}

// traceArgs is a tool call's args as traced: with "_weil" naming the ADK
// function call it was, so a node can be matched to the session's events.
func traceArgs(args map[string]any, functionCallID string) map[string]any {
	if functionCallID == "" {
		return args
	}
	out := make(map[string]any, len(args)+1)
	for k, v := range args {
		out[k] = v
	}
	out["_weil"] = map[string]any{"framework": "adk", "tool_call_id": functionCallID}
	return out
}

// TraceEvent encodes the content of a tool call's node, the JSON object
// {"args", "result", "tool"}, exactly as the Python SDK stores it:
// json.dumps(content, sort_keys=True) — keys sorted at every level, ", " and
// ": " separators, non-ASCII escaped as \uXXXX.
func TraceEvent(tool string, args, result map[string]any) (string, error) {
	b, err := client.PythonDumpsValue(map[string]any{"tool": tool, "args": args, "result": result}, true)
	if err != nil {
		return "", err
	}
	return string(b), nil
}

// traceRoot is the text of the message that started the run, or its JSON
// encoding if it has no text.
func traceRoot(c *genai.Content) string {
	if c == nil {
		return ""
	}
	var texts []string
	for _, p := range c.Parts {
		if p != nil && p.Text != "" {
			texts = append(texts, p.Text)
		}
	}
	if len(texts) > 0 {
		return strings.Join(texts, "\n")
	}
	b, _ := json.Marshal(c)
	return string(b)
}
