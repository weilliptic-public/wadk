package main

import (
	"fmt"

	"google.golang.org/adk/v2/agent"
	"google.golang.org/adk/v2/agent/llmagent"
	"google.golang.org/adk/v2/model"
	"google.golang.org/adk/v2/tool"
	"google.golang.org/adk/v2/tool/functiontool"

	weiladk "github.com/weilliptic-public/wadk/adk/go/weil_adk"
)

type orderArgs struct {
	Quantity int `json:"quantity" jsonschema:"Number of coffee bags"`
}

type orderResult struct {
	Message string `json:"message"`
}

func calculatePrice(_ agent.Context, args orderArgs) (orderResult, error) {
	return orderResult{Message: fmt.Sprintf("Subtotal: $%d", args.Quantity*14)}, nil
}

func reserveInventory(_ agent.Context, args orderArgs) (orderResult, error) {
	return orderResult{Message: fmt.Sprintf("Reserved %d items; delivery tomorrow.", args.Quantity)}, nil
}

func newPricingAgent(id *weiladk.Identity, m model.LLM) (agent.Agent, error) {
	priceTool, err := functiontool.New(functiontool.Config{
		Name: "calculate_price", Description: "Calculate the price for an order of coffee bags.",
	}, calculatePrice)
	if err != nil {
		return nil, err
	}
	return weiladk.NewLLMAgent(id, llmagent.Config{
		Name: "pricing_agent", Description: "Calculates order prices.", Model: m,
		Instruction: "Always call calculate_price for the requested quantity.", Tools: []tool.Tool{priceTool},
	})
}

func newFulfillmentAgent(id *weiladk.Identity, m model.LLM) (agent.Agent, error) {
	reserveTool, err := functiontool.New(functiontool.Config{
		Name: "reserve_inventory", Description: "Reserve coffee bags for an order and check delivery.",
	}, reserveInventory)
	if err != nil {
		return nil, err
	}
	return weiladk.NewLLMAgent(id, llmagent.Config{
		Name: "fulfillment_agent", Description: "Reserves inventory and reports delivery.", Model: m,
		Instruction: "Always call reserve_inventory for the requested quantity.", Tools: []tool.Tool{reserveTool},
	})
}
