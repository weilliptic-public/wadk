package applet

import (
	"github.com/weilliptic-public/wadk/adk/go/weil_go/types"
	"github.com/weilliptic-public/wadk/adk/go/weil_go/weil_applets/fungible"
)

const total_supply = 100_000_000_000

type YutakaAppletState struct {
	Inner fungible.FungibleToken
}

func NewYutakaAppletState() (*YutakaAppletState, error) {
	euler := YutakaAppletState{
		Inner: *fungible.NewFungibleToken("Yutaka", "YTK"),
	}
	err := euler.Inner.Mint(total_supply)
	if err != nil {
		return nil, err
	}
	return &euler, nil
}

// query
func (obj *YutakaAppletState) Name() string {
	result := obj.Inner.GetName()
	return result
}

// query
func (obj *YutakaAppletState) Symbol() string {
	result := obj.Inner.GetSymbol()
	return result
}

// query
func (obj *YutakaAppletState) Decimals() uint8 {
	return 6
}

// query
func (obj *YutakaAppletState) Details() *types.Tuple3[string, string, uint8] {
	result := &types.Tuple3[string, string, uint8]{
		F0: obj.Inner.GetName(),
		F1: obj.Inner.GetSymbol(),
		F2: obj.Decimals(),
	}
	return result
}

// query
func (obj *YutakaAppletState) TotalSupply() uint64 {
	result := obj.Inner.GetTotalSupply()
	return result
}

// query
func (obj *YutakaAppletState) BalanceFor(addr string) (*uint64, error) {
	result, err := obj.Inner.BalanceFor(addr)

	if err != nil {
		return nil, err
	}

	return result, nil
}

// mutate
func (obj *YutakaAppletState) Transfer(toAddr string, amount uint64) error {
	err := obj.Inner.Transfer(toAddr, amount)
	return err
}

// mutate
func (obj *YutakaAppletState) Approve(spender string, amount uint64) {
	obj.Inner.Approve(spender, amount)
}

// mutate
func (obj *YutakaAppletState) TransferFrom(fromAddr string, toAddr string, amount uint64) error {
	err := obj.Inner.TransferFrom(fromAddr, toAddr, amount)
	return err
}

// query
func (obj *YutakaAppletState) Allowance(owner string, spender string) uint64 {
	result := obj.Inner.Allowance(owner, spender)
	return result
}
