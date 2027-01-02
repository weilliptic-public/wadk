import { Runtime } from './runtime'
import { JSON } from 'json-as'
import { WeilError } from './error'
import { Result } from './result'
import { Box } from './primitives'

/**
 * Arguments for the ledger balance_for method.
 */
@json
class LedgerBalanceMethodArgs {
  /** The address to query */
  addr: string = ''
  /** The token symbol to query */
  symbol: string = ''
}

/**
 * Arguments for the ledger balances_for method.
 */
@json
class LedgerBalancesMethodArgs {
  /** The address to query */
  addr: string = ''
}

/**
 * Arguments for the ledger transfer method.
 */
@json
class LedgerTransferMethodArgs {
  /** The token symbol to transfer */
  symbol: string = ''
  /** The address to transfer from */
  from_addr: string = ''
  /** The address to transfer to */
  to_addr: string = ''
  /** The amount to transfer */
  amount: u64 = 0
}

/**
 * Arguments for the ledger mint method.
 */
@json
class LedgerMintMethodArgs {
  /** The token symbol to mint */
  symbol: string = ''
  /** The address to mint to */
  to_addr: string = ''
  /** The amount to mint */
  amount: u64 = 0
}

/**
 * Arguments for the ledger burn method.
 */
@json
class LedgerBurnMethodArgs {
  /** The token symbol to burn */
  symbol: string = ''
  /** The account to burn from */
  account: string = ''
  /** The amount to burn */
  amount: u64 = 0
}

/**
 * One token balance returned by `LedgerProxy.balancesFor`.
 */
export class LedgerBalance {
  /** The token symbol */
  symbol: string
  /** The balance of that token */
  balance: u64

  constructor(symbol: string, balance: u64) {
    this.symbol = symbol
    this.balance = balance
  }
}

/** Index of the first character at or after `i` that isn't JSON whitespace. */
function skipWhitespace(json: string, i: i32): i32 {
  while (i < json.length) {
    const c = json.charCodeAt(i)
    if (c != 0x20 && c != 0x09 && c != 0x0a && c != 0x0d) break
    i++
  }
  return i
}

/**
 * Parses `[["SYM",123],...]` into balances, or returns null when the text
 * isn't in that shape. Symbols go through `JSON.parse<string>` so escapes are
 * decoded.
 */
function parseBalances(json: string): Array<LedgerBalance> | null {
  const balances = new Array<LedgerBalance>()
  let i = skipWhitespace(json, 0)
  if (i >= json.length || json.charCodeAt(i) != 0x5b /* [ */) return null
  i = skipWhitespace(json, i + 1)
  if (i < json.length && json.charCodeAt(i) == 0x5d /* ] */) return balances

  while (i < json.length) {
    // [
    if (json.charCodeAt(i) != 0x5b) return null
    i = skipWhitespace(json, i + 1)

    // "symbol", with backslash escapes
    if (i >= json.length || json.charCodeAt(i) != 0x22 /* " */) return null
    let end = i + 1
    while (end < json.length && json.charCodeAt(end) != 0x22) {
      end += json.charCodeAt(end) == 0x5c /* \ */ ? 2 : 1
    }
    if (end >= json.length) return null
    const symbol = JSON.parse<string>(json.substring(i, end + 1))
    i = skipWhitespace(json, end + 1)

    // ,
    if (i >= json.length || json.charCodeAt(i) != 0x2c /* , */) return null
    i = skipWhitespace(json, i + 1)

    // balance digits
    const digitsStart = i
    while (i < json.length && json.charCodeAt(i) >= 0x30 && json.charCodeAt(i) <= 0x39) i++
    if (i == digitsStart) return null
    const balance = U64.parseInt(json.substring(digitsStart, i))
    i = skipWhitespace(json, i)

    // ]
    if (i >= json.length || json.charCodeAt(i) != 0x5d) return null
    balances.push(new LedgerBalance(symbol, balance))
    i = skipWhitespace(json, i + 1)

    // , or the closing ]
    if (i >= json.length) return null
    const c = json.charCodeAt(i)
    if (c == 0x5d) return balances
    if (c != 0x2c) return null
    i = skipWhitespace(json, i + 1)
  }

  return null
}

/**
 * Client stub for calling the platform Ledger applet.
 * Provides methods for querying balances, transferring, minting and burning tokens.
 */
export class LedgerProxy {
  /**
   * Fetches all token balances for a given address.
   * 
   * @param addr - The address to query balances for
   * @returns A Result containing one entry per token symbol, or an error
   */
  static balancesFor(addr: string): Result<Array<LedgerBalance>, WeilError> {
    // Serialize the method arguments to JSON
    const serializedArgs: string = JSON.stringify<LedgerBalancesMethodArgs>({
      addr,
    })

    // The Ledger replies with a list of (symbol, balance) pairs, e.g.
    // [["WUSD",100],["YTK",5]], which json-as can't parse into a type
    const result = Runtime.callAppletRaw(
      Runtime.ledgerAppletId(),
      'balances_for',
      serializedArgs,
    )

    if (!result.isOk()) {
      return Result.Err<Array<LedgerBalance>, WeilError>(result.tryError())
    }

    const balances = parseBalances(result.tryValue())
    if (balances == null) {
      return Result.Err<Array<LedgerBalance>, WeilError>(
        WeilError.CrossAppletCallResultDeserializationError({
          applet_id: Runtime.ledgerAppletId(),
          method_name: 'balances_for',
          err_msg: 'expected a list of [symbol, balance] pairs',
        })
      )
    }

    return Result.Ok<Array<LedgerBalance>, WeilError>(balances)
  }

  /**
   * Fetches the balance of a specific token for a given address.
   * 
   * @param addr - The address to query
   * @param symbol - The token symbol to query
   * @returns A Result containing the balance, or an error
   */
  static balanceFor(addr: string, symbol: string): Result<Box<u64>, WeilError> {
    const serializedArgs: string = JSON.stringify<LedgerBalanceMethodArgs>({
      addr,
      symbol,
    })

    // Call applet method and return the balance
    return Runtime.callApplet<u64>(
      Runtime.ledgerAppletId(),
      'balance_for',
      serializedArgs,
    )
  }

  /**
   * Transfers a token from one address to another.
   * 
   * @param symbol - The token symbol to transfer
   * @param fromAddr - The address to transfer from
   * @param toAddr - The address to transfer to
   * @param amount - The amount to transfer
   * @returns A Result indicating success or failure
   */
  static transfer(
    symbol: string,
    fromAddr: string,
    toAddr: string,
    amount: u64,
  ): Result<Box<i32>, WeilError> {
    // Serialize the method arguments to JSON
    const serializedArgs: string = JSON.stringify<LedgerTransferMethodArgs>({
      symbol,
      from_addr: fromAddr,
      to_addr: toAddr,
      amount,
    })

    // Call applet method to transfer tokens
    return Runtime.callApplet<i32>(
      Runtime.ledgerAppletId(),
      'transfer',
      serializedArgs,
    )
  }

  /**
   * Mints new tokens to a given address.
   * 
   * @param symbol - The token symbol to mint
   * @param toAddr - The address to mint tokens to
   * @param amount - The amount to mint
   * @returns A Result indicating success or failure
   */
  static mint(
    symbol: string,
    toAddr: string,
    amount: u64
  ): Result<Box<i32>, WeilError>{
    // Serialize the method arguments to JSON
    const serializedArgs: string = JSON.stringify<LedgerMintMethodArgs>({
      symbol,
      to_addr: toAddr,
      amount,
    })

    // Call applet method to transfer tokens
    return Runtime.callApplet<i32>(
      Runtime.ledgerAppletId(),
      'mint',
      serializedArgs,
    )
  }

  /**
   * Burns tokens from a given account.
   * 
   * @param symbol - The token symbol to burn
   * @param account - The account to burn tokens from
   * @param amount - The amount to burn
   * @returns A Result indicating success or failure
   */
  static burn(
    symbol: string,
    account: string,
    amount: u64
  ): Result<Box<i32>, WeilError>{
    // Serialize the method arguments to JSON
    const serializedArgs: string = JSON.stringify<LedgerBurnMethodArgs>({
      symbol,
      account,
      amount,
    })

    // Call applet method to burn tokens
    return Runtime.callApplet<i32>(
      Runtime.ledgerAppletId(),
      'burn',
      serializedArgs,
    )
  }
}
