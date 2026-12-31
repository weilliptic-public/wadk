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
	var resp *types.Result[runtime.WeilValue[applet.AsciiArtAppletState, interface{}], errors.WeilError]
	state, err := applet.NewAsciiArtAppletState()

	if err != nil {
		var newErr errors.WeilError = errors.NewFunctionReturnedWithError("AsciiArtAppletState", err)
		resp = types.NewErrResult[runtime.WeilValue[applet.AsciiArtAppletState, interface{}], errors.WeilError](&newErr)
	} else {
		resp = types.NewOkResult[runtime.WeilValue[applet.AsciiArtAppletState, interface{}], errors.WeilError](runtime.NewWeilValueWithStateAndOkValue[applet.AsciiArtAppletState, interface{}](state, nil))
	}

	runtime.SetStateAndResult(resp)
}

//export name
func Name() {
	applet.Name()
}

//export balance_of
func BalanceOf() {
	applet.BalanceOf()
}

//export owner_of
func OwnerOf() {
	applet.OwnerOf()
}

//export details
func Details() {
	applet.Details()
}

//export approve
func Approve() {
	applet.Approve()
}

//export set_approve_for_all
func SetApproveForAll() {
	applet.SetApproveForAll()
}

//export transfer
func Transfer() {
	applet.Transfer()
}

//export transfer_from
func TransferFrom() {
	applet.TransferFrom()
}

//export get_approved
func GetApproved() {
	applet.GetApproved()
}

//export is_approved_for_all
func IsApprovedForAll() {
	applet.IsApprovedForAll()
}

//export mint
func Mint() {
	applet.Mint()
}

//export method_kind_data
func MethodKindData() {
	methodKindMapping := jsonmap.New()

	methodKindMapping.Set("name", "query")
	methodKindMapping.Set("balance_of", "query")
	methodKindMapping.Set("owner_of", "query")
	methodKindMapping.Set("details", "query")
	methodKindMapping.Set("approve", "mutate")
	methodKindMapping.Set("set_approve_for_all", "mutate")
	methodKindMapping.Set("transfer", "mutate")
	methodKindMapping.Set("transfer_from", "mutate")
	methodKindMapping.Set("get_approved", "query")
	methodKindMapping.Set("is_approved_for_all", "query")
	methodKindMapping.Set("mint", "mutate")

	resp := types.NewOkResult[jsonmap.Map, errors.WeilError](methodKindMapping)
	runtime.SetResult(resp)
}

func main() {}
