# ledger-api

`make deploy ENV=<env>` builds the image, pushes it, renders `deploy/templates/*` with the values
file `deploy/values-<env>.yaml` and applies the result to that environment's cluster. A staging
deploy takes about 25 minutes.

Templates use Go template syntax: `{{ .Values.<path> }}` reads a key from the values file, and
`{{ required "<message>" .Values.<path> }}` stops the render when the key is missing.
