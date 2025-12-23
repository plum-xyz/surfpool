# surfpool-supervisor-api

Small **HTTPS REST API** for managing **persistent Surfnet** instances (each Surfnet runs as a detached `surfpool start --daemon` OS process).

## Config

Environment variables:

- `SURFPOOL_SUPERVISOR_BIND` (default `127.0.0.1:3443`)
- `SURFPOOL_SUPERVISOR_TLS_CERT_PEM` (path to PEM cert)
- `SURFPOOL_SUPERVISOR_TLS_KEY_PEM` (path to PEM private key)
- `SURFPOOL_SUPERVISOR_ALLOW_HTTP` (`true|false`, default `false`)
- `SURFPOOL_SUPERVISOR_STATE_PATH` (optional registry path)
- `SURFPOOL_BIN` (path to `surfpool` binary, default `surfpool`)

The registry is stored at:
- `$SURFPOOL_SUPERVISOR_STATE_PATH`, else
- `$HOME/.surfpool/supervisor/surfnets.json`

## Dev TLS (self-signed)

```bash
mkdir -p .certs
openssl req -x509 -newkey rsa:2048 -nodes \
  -keyout .certs/key.pem -out .certs/cert.pem \
  -days 365 -subj "/CN=localhost"
```

## Run

```bash
export SURFPOOL_SUPERVISOR_TLS_CERT_PEM="$PWD/.certs/cert.pem"
export SURFPOOL_SUPERVISOR_TLS_KEY_PEM="$PWD/.certs/key.pem"

cargo run -p surfpool-supervisor-api
```

## API

- `GET /health`
- `GET /v1/surfnets`
- `POST /v1/surfnets` → starts a new persistent surfnet
- `GET /v1/surfnets/{id}`
- `POST /v1/surfnets/{id}/stop` → shuts down surfnet via RPC admin `exit`
- `POST /v1/surfnets/{id}/rpc` → JSON-RPC proxy to that surfnet

### Example: create a surfnet

```bash
curl -k -X POST https://127.0.0.1:3443/v1/surfnets \
  -H 'content-type: application/json' \
  -d '{}'
```

### Example: proxy an RPC call

```bash
curl -k https://127.0.0.1:3443/v1/surfnets/0/rpc \
  -H 'content-type: application/json' \
  -d '{"method":"getEpochInfo","params":[]}'
```


