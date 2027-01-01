package applet

type CrossCounterAppletState struct {
}

func NewCrossCounterAppletState() (*CrossCounterAppletState, error) {
    return &CrossCounterAppletState {}, nil
}

// query
func (obj *CrossCounterAppletState) FetchCounterFrom(appletId string) uint32 {
    counter := newCounter(appletId)
    c, err := counter.getCount()
    if err != nil {
        return 0
    }

    return *c
}

// mutate
func (obj *CrossCounterAppletState) IncrementCounterOf(appletId string) {
    counter := newCounter(appletId)
    counter.increment()
}
