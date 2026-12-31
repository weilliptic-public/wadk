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

//export tools
func Tools() {
	applet.Tools()
}

//export init
func Init() {
    var resp *types.Result[runtime.WeilValue[applet.CollectionsAppletState, interface{}], errors.WeilError]
	state, err := applet.NewCollectionsAppletState()

    if err != nil {
		var newErr errors.WeilError = errors.NewFunctionReturnedWithError("NewCollectionsAppletState", err)
		resp = types.NewErrResult[runtime.WeilValue[applet.CollectionsAppletState, interface{}], errors.WeilError](&newErr)
    } else {
		resp = types.NewOkResult[runtime.WeilValue[applet.CollectionsAppletState, interface{}], errors.WeilError](runtime.NewWeilValueWithStateAndOkValue[applet.CollectionsAppletState, interface{}](state, nil))
    }

	runtime.SetStateAndResult(resp)
}

//export get
func Get() {
    applet.Get()
}

//export set
func Set() {
    applet.Set()
}

//export method_kind_data
func MethodKindData() {
    methodKindMapping := jsonmap.New()

    methodKindMapping.Set("get", "query")
    methodKindMapping.Set("set", "mutate")


    resp := types.NewOkResult[jsonmap.Map, errors.WeilError](methodKindMapping)
	runtime.SetResult(resp)
}

func main() {}
