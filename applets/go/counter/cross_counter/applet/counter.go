package applet

import (
	"github.com/weilliptic-public/wadk/adk/go/weil_go/runtime"
)

type Counter struct {
	AppletId string `json:"applet_id"`
}

func newCounter(appletId string) *Counter {
	return &Counter{
		appletId,
	}
}

func (c *Counter) getCount() (*uint32, error) {
	resp, err := runtime.CallApplet[uint32](c.AppletId, "get_count", "")

	if err != nil {
		return nil, err
	} else {
		return resp, nil
	}
}

func (c *Counter) increment() error {
	_, err := runtime.CallApplet[interface{}](c.AppletId, "increment", "")

	if err != nil {
		return err
	} else {
		return nil
	}
}
