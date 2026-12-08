// Run from weil_adk: go run ./examples/multi_agent_trace
//
// Set ANTHROPIC_API_KEY and WEIL_SENTINEL_HOST. For Agent Registry identities,
// set WEIL_IDENTITY_<NAME> and WEIL_SECRET_KEY_<NAME> for each of:
// TRACE_PLANNER, TRACE_PRICING and TRACE_FULFILLMENT. Alternatively, set
// WEIL_WALLET_<NAME> to wallet files; devnet.Agent otherwise creates wallets.
// The identities need access to the tracer and WeilStream applets.
package main

import (
	"context"
	"log"
	"net"
	"net/http"

	"google.golang.org/adk/v2/agent/llmagent"
	"google.golang.org/adk/v2/agent/remoteagent/v2"
	"google.golang.org/adk/v2/plugin"
	"google.golang.org/adk/v2/runner"
	"google.golang.org/adk/v2/tool"

	weiladk "github.com/weilliptic-public/wadk/adk/go/weil_adk"
	"github.com/weilliptic-public/wadk/adk/go/weil_adk/internal/devnet"
)

func main() {
	ctx := context.Background()
	plannerID := devnet.Must(devnet.Agent(ctx, "trace-planner"))
	if org := plannerID.Org(); org == nil || org.Name == "" {
		log.Fatal("trace planner needs a wallet linked to an organization to publish its trace")
	}
	pricingID := devnet.Must(devnet.Agent(ctx, "trace-pricing"))
	fulfillmentID := devnet.Must(devnet.Agent(ctx, "trace-fulfillment"))

	model := devnet.Claude()
	pricing := devnet.Must(newPricingAgent(pricingID, model))
	fulfillment := devnet.Must(newFulfillmentAgent(fulfillmentID, model))

	// Serve the fulfillment agent over signed A2A on a local HTTP port.
	listener := devnet.Must(net.Listen("tcp", "127.0.0.1:0"))
	baseURL := "http://" + listener.Addr().String()
	handler := devnet.Must(weiladk.ToSecureA2A(fulfillment, baseURL))
	server := &http.Server{Handler: handler}
	go func() { _ = server.Serve(listener) }()
	defer server.Close()
	remote := devnet.Must(weiladk.NewA2A(plannerID, remoteagent.A2AConfig{
		Name: "fulfillment_agent", Description: "Reserve inventory and report delivery.",
		AgentCardProvider: remoteagent.NewAgentCardProvider(baseURL),
	}))
	planner := devnet.Must(weiladk.NewLLMAgent(plannerID, llmagent.Config{
		Name: "planner", Model: model,
		Instruction: "For every order call both pricing_agent and fulfillment_agent, then summarize their results.",
		Tools:       []tool.Tool{weiladk.NewAgentTool(pricing, nil), weiladk.NewAgentTool(remote, nil)},
	}))
	p := devnet.Must(weiladk.NewPlugin(plugin.Config{}, weiladk.WithTracing(weiladk.TraceConfig{})))
	r := devnet.NewRunner("identity-trace", planner, runner.PluginConfig{Plugins: []*plugin.Plugin{p}})
	devnet.Must(devnet.Run(ctx, r, "order", "Order two bags of coffee. Get the price and reserve inventory."))
	devnet.Must(0, p.Close())
}
