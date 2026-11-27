# Shared SDK contract

The TypeScript, Python and Rust SDKs exercise the same ordered HTTP exchanges against a local test transport. The model names, prices, IDs and timestamps in the fixture are illustrative. The canonical file lives in the [TypeScript repository](https://github.com/uRouter/urouter-typescript/blob/main/contract/v1/scenarios.json).

[Version 1 scenarios](v1/scenarios.json) use gateway-relative paths, including the query string. Each request specifies a method and path, with optional headers and a JSON body. The headers include only those relevant to that exchange. A response supplies an HTTP status and headers, plus either a JSON value or the raw UTF-8 event stream in `sse`.

| Scenario | Client behavior |
| --- | --- |
| `catalog` | Read a per-token decimal rate exactly and distinguish a missing credit hold from zero. |
| `responses_tool` | Assemble the streamed function arguments, then continue the saved response with the tool result and matching call ID. |
| `media` | Keep polling the same job after execution succeeds while settlement is pending. Use the artifact path once delivery is ready. |
| `billing_recovery` | Preserve the original request ID from the HTTP 409, then look up its outstanding hold with one GET. |

The SHA-256 of this revision of `v1/scenarios.json` is `861c6c3ff37a1b67ea2865736c54410228045e99bd0303f5b823135f16418cdf`. When updating the fixtures, validate the exchanges against the [public OpenAPI document](https://urouter.net/docs/openapi.json), copy the canonical file byte for byte to each SDK and run their client tests.
