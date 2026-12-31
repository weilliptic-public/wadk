package main

import (
	"main/applet"

	"github.com/weilliptic-public/jsonmap"
	"github.com/weilliptic-public/wadk/adk/go/weil_go/errors"
	"github.com/weilliptic-public/wadk/adk/go/weil_go/runtime"
	"github.com/weilliptic-public/wadk/adk/go/weil_go/types"
)

//export __new
func New(len uint, _id uint8) uintptr {
	return runtime.Allocate(len)
}

//export __free
func Free(ptr uintptr, len uint) {
	runtime.Deallocate(ptr, len)
}

//export init
func Init() {
	var resp *types.Result[runtime.WeilValue[applet.YutakaAppletState, interface{}], errors.WeilError]
	state, err := applet.NewYutakaAppletState()

	if err != nil {
		var newErr errors.WeilError = errors.NewFunctionReturnedWithError("NewYutakaAppletState", err)
		resp = types.NewErrResult[runtime.WeilValue[applet.YutakaAppletState, interface{}], errors.WeilError](&newErr)
	} else {
		resp = types.NewOkResult[runtime.WeilValue[applet.YutakaAppletState, interface{}], errors.WeilError](runtime.NewWeilValueWithStateAndOkValue[applet.YutakaAppletState, interface{}](state, nil))
	}

	runtime.SetStateAndResult(resp)
}

//export name
func Name() {
	applet.Name()
}

//export symbol
func Symbol() {
	applet.Symbol()
}

//export decimals
func Decimals() {
	applet.Decimals()
}

//export details
func Details() {
	applet.Details()
}

//export total_supply
func TotalSupply() {
	applet.TotalSupply()
}

//export balance_for
func BalanceFor() {
	applet.BalanceFor()
}

//export transfer
func Transfer() {
	applet.Transfer()
}

//export approve
func Approve() {
	applet.Approve()
}

//export transfer_from
func TransferFrom() {
	applet.TransferFrom()
}

//export allowance
func Allowance() {
	applet.Allowance()
}

//export method_kind_data
func MethodKindData() {
	methodKindMapping := jsonmap.New()

	methodKindMapping.Set("name", "query")
	methodKindMapping.Set("symbol", "query")
	methodKindMapping.Set("decimals", "query")
	methodKindMapping.Set("details", "query")
	methodKindMapping.Set("total_supply", "query")
	methodKindMapping.Set("balance_for", "query")
	methodKindMapping.Set("transfer", "mutate")
	methodKindMapping.Set("approve", "mutate")
	methodKindMapping.Set("transfer_from", "mutate")
	methodKindMapping.Set("allowance", "query")

	resp := types.NewOkResult[jsonmap.Map, errors.WeilError](methodKindMapping)
	runtime.SetResult(resp)
}

func main() {}
