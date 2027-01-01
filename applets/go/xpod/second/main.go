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
	var resp *types.Result[runtime.WeilValue[applet.SecondAppletState, interface{}], errors.WeilError]
	state, err := applet.NewSecondAppletState()

	if err != nil {
		var newErr errors.WeilError = errors.NewFunctionReturnedWithError("NewSecondAppletState", err)
		resp = types.NewErrResult[runtime.WeilValue[applet.SecondAppletState, interface{}], errors.WeilError](&newErr)
	} else {
		resp = types.NewOkResult[runtime.WeilValue[applet.SecondAppletState, interface{}], errors.WeilError](runtime.NewWeilValueWithStateAndOkValue[applet.SecondAppletState, interface{}](state, nil))
	}

	runtime.SetStateAndResult(resp)
}

//export get_list
func GetList() {
	applet.GetList()
}

//export set_val
func SetVal() {
	applet.SetVal()
}

//export method_kind_data
func MethodKindData() {
	methodKindMapping := jsonmap.New()

	methodKindMapping.Set("get_list", "query")
	methodKindMapping.Set("set_val", "mutate")

	resp := types.NewOkResult[jsonmap.Map, errors.WeilError](methodKindMapping)
	runtime.SetResult(resp)
}

func main() {}
