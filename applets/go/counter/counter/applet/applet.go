package applet

type CounterAppletState struct {
    Val uint32 `json:"inner"`
}

func NewCounterAppletState() (*CounterAppletState, error) {
    return &CounterAppletState {
	Val: 0,
    }, nil
}

// query
func (obj *CounterAppletState) GetCount() uint32 {
     return obj.Val
}

// mutate
func (obj *CounterAppletState) Increment() {
    obj.Val++
}

// mutate
func (obj *CounterAppletState) SetValue(val uint32) {
    obj.Val = val
}
