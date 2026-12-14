package client

import (
	"context"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strings"
	"time"

	"github.com/weilliptic-public/wadk/adk/go/weil_wallet/api"
	"github.com/weilliptic-public/wadk/adk/go/weil_wallet/transaction"
	"github.com/weilliptic-public/wadk/adk/go/weil_wallet/wallet"
)

// AuthSigner signs the exact bytes of a Sentinel challenge and returns the
// hex-encoded 64-byte compact secp256k1 signature (R‖S) over its SHA-256
// digest. Implement Sign on your own type, such as a KMS client that respects
// ctx, or adapt a plain function with AuthSignerFunc:
//
//	// a type with a Sign method
//	type kmsSigner struct{ svc *kms.Client; keyID string }
//	func (k kmsSigner) Sign(ctx context.Context, msg []byte) (string, error) { ... }
//	c, err := client.FromIdentity(ctx, identity, kmsSigner{svc, keyID})
//
//	// a plain function
//	c, err := client.FromIdentity(ctx, identity, client.AuthSignerFunc(signChallenge))
type AuthSigner interface {
	Sign(ctx context.Context, message []byte) (string, error)
}

// AuthSignerFunc adapts an ordinary function to an AuthSigner, as
// http.HandlerFunc does for http.Handler.
type AuthSignerFunc func(ctx context.Context, message []byte) (string, error)

// Sign calls f.
func (f AuthSignerFunc) Sign(ctx context.Context, message []byte) (string, error) {
	return f(ctx, message)
}

// Signer produces the hex signature for a payload on behalf of an account.
//
// payload is the JSON object to sign. Signers that sign locally must sign its
// canonical form (see CanonicalJSON): SHA-256 over key-sorted, compact JSON,
// which is what the node rebuilds to verify.
type Signer interface {
	Sign(ctx context.Context, account *wallet.Account, payload map[string]any) (string, error)
}

// SignerFunc adapts a function to the Signer interface.
type SignerFunc func(ctx context.Context, account *wallet.Account, payload map[string]any) (string, error)

func (f SignerFunc) Sign(ctx context.Context, account *wallet.Account, payload map[string]any) (string, error) {
	return f(ctx, account, payload)
}

// CanonicalJSON returns the bytes a payload is signed over: compact JSON with
// object keys sorted at every level, matching the node's BTreeMap encoding.
func CanonicalJSON(payload map[string]any) ([]byte, error) {
	return transaction.BtreeMapToJson(transaction.ValueToBtreeMap(payload))
}

// LocalSigner signs with the account's own secret key.
type LocalSigner struct{}

func (LocalSigner) Sign(_ context.Context, account *wallet.Account, payload map[string]any) (string, error) {
	canonical, err := CanonicalJSON(payload)
	if err != nil {
		return "", err
	}
	signature, err := account.Sign(canonical)
	if err != nil {
		return "", err
	}
	return *signature, nil
}

// remoteSignDomain prefixes the challenge an agent auth signer signs for a
// remote signing request, separating it from wallet lookup signatures.
const remoteSignDomain = "REMOTE_SIGN:"

// RemoteSigner asks Sentinel to sign transactions for an agent identity.
// FromIdentity configures it automatically.
type RemoteSigner struct {
	HTTPClient   *http.Client
	SentinelHost string
	// Identity is the Agent Registry identity whose wallet signs the payload;
	// AuthSigner authenticates every remote signing request.
	Identity   string
	AuthSigner AuthSigner
}

func (s *RemoteSigner) Sign(ctx context.Context, _ *wallet.Account, payload map[string]any) (string, error) {
	if s.Identity == "" || s.AuthSigner == nil {
		return "", errors.New("remote signing requires an identity and auth signer")
	}

	payloadJSON, err := CanonicalJSON(payload)
	if err != nil {
		return "", err
	}
	requestTime := time.Now().UnixMilli()
	digest := sha256.Sum256(payloadJSON)

	challenge := make([]byte, 0, len(remoteSignDomain)+len(s.Identity)+8+len(digest))
	challenge = append(challenge, remoteSignDomain...)
	challenge = append(challenge, s.Identity...)
	challenge = binary.BigEndian.AppendUint64(challenge, uint64(requestTime))
	challenge = append(challenge, digest[:]...)

	challengeSignature, err := s.AuthSigner.Sign(ctx, challenge)
	if err != nil {
		return "", err
	}

	body := map[string]any{
		"identity":  s.Identity,
		"timestamp": requestTime,
		"signature": challengeSignature,
		"payload":   json.RawMessage(payloadJSON),
	}
	raw, err := api.PostJSONRaw(ctx, s.HTTPClient, s.SentinelHost, "sign_payload", body)
	if err != nil {
		return "", err
	}
	return parseSignPayloadResponse(raw)
}

// parseSignPayloadResponse accepts {"signature": hex}, {"Ok": hex}, or a bare
// hex body, and surfaces {"Err": ...} as an error.
func parseSignPayloadResponse(raw []byte) (string, error) {
	var obj map[string]json.RawMessage
	if err := json.Unmarshal(raw, &obj); err == nil {
		for _, key := range []string{"signature", "Ok"} {
			var sig string
			if v, ok := obj[key]; ok && json.Unmarshal(v, &sig) == nil && sig != "" {
				return sig, nil
			}
		}
		if v, ok := obj["Err"]; ok {
			return "", fmt.Errorf("sign_payload failed: %s", string(v))
		}
		return "", fmt.Errorf("sign_payload failed: response carries no signature")
	}

	bare := strings.Trim(strings.TrimSpace(string(raw)), `"`)
	if decoded, err := hex.DecodeString(bare); err == nil && len(decoded) == 64 {
		return bare, nil
	}
	return "", fmt.Errorf("sign_payload failed: unexpected response")
}
