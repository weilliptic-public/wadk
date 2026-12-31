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
    var resp *types.Result[runtime.WeilValue[applet.SlackAppletState, interface{}], errors.WeilError]
	state, err := applet.NewSlackAppletState()

    if err != nil {
		var newErr errors.WeilError = errors.NewFunctionReturnedWithError("NewSlackAppletState", err)
		resp = types.NewErrResult[runtime.WeilValue[applet.SlackAppletState, interface{}], errors.WeilError](&newErr)
    } else {
		resp = types.NewOkResult[runtime.WeilValue[applet.SlackAppletState, interface{}], errors.WeilError](runtime.NewWeilValueWithStateAndOkValue[applet.SlackAppletState, interface{}](state, nil))
    }

	runtime.SetStateAndResult(resp)
}

//export tools
func Tools() {{
	applet.Tools()
}}

//export list_users
func ListUsers() {
    applet.ListUsers()
}

//export list_public_channels
func ListPublicChannels() {
    applet.ListPublicChannels()
}

//export list_private_channels
func ListPrivateChannels() {
    applet.ListPrivateChannels()
}

//export get_conversations_from_channel
func GetConversationsFromChannel() {
    applet.GetConversationsFromChannel()
}

//export get_conversations_with_user
func GetConversationsWithUser() {
    applet.GetConversationsWithUser()
}

//export send_message_to_channel
func SendMessageToChannel() {
    applet.SendMessageToChannel()
}

//export send_message_to_user
func SendMessageToUser() {
    applet.SendMessageToUser()
}

//export method_kind_data
func MethodKindData() {
    methodKindMapping := jsonmap.New()

    methodKindMapping.Set("list_users", "query")
    methodKindMapping.Set("list_public_channels", "query")
    methodKindMapping.Set("list_private_channels", "query")
    methodKindMapping.Set("get_conversations_from_channel", "query")
    methodKindMapping.Set("get_conversations_with_user", "query")
    methodKindMapping.Set("send_message_to_channel", "query")
    methodKindMapping.Set("send_message_to_user", "query")


    resp := types.NewOkResult[jsonmap.Map, errors.WeilError](methodKindMapping)
	runtime.SetResult(resp)
}

func main() {}
