package api

import (
	"github.com/weilliptic-public/wadk/adk/go/weil_go/types"
	"github.com/weilliptic-public/wadk/adk/go/weil_wallet/transaction"
)

type Verifier struct {
	Ty string `json:"type"`
}

type UserTransaction struct {
	Ty               string                `json:"type"`
	AppletAddress    string                `json:"applet_address"`
	AppletMethod     string                `json:"applet_method"`
	AppletInputBytes *types.Option[string] `json:"applet_input_bytes"`
	ShouldHideArgs   bool                  `json:"should_hide_args"`
}

type Transaction struct {
	IsXpod    bool                           `json:"is_xpod"`
	TxnHeader *transaction.TransactionHeader `json:"txn_header"`
	Verifier  *Verifier                      `json:"verifier"`
	UserTxn   *UserTransaction               `json:"user_txn"`
}

type SubmitTxnRequest struct {
	Transaction *Transaction `json:"transaction"`
}
