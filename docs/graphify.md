# Knowledge graph (graphify)

`graphify-out/` holds a knowledge graph of this repository: code (AST) and docs (semantic), with
communities, god nodes and surprising connections. It answers "where is X" and "what touches Y"
without grepping the whole tree.

| File | What it is |
|---|---|
| `graphify-out/GRAPH_REPORT.md` | Start here: god nodes, communities, surprising connections, suggested questions. |
| `graphify-out/graph.json` | The full graph (queried by the tool; large, do not open in an editor). |
| `graphify-out/graph.html` | Interactive community view, open in a browser. |
| `graphify-out/manifest.json` | File hashes, so an update re-reads only what changed. |

The graph is committed. The tool and its working files are not: `graphify-out/cache/` and
`graphify-out/.graphify_*` are in `.gitignore`.

## Recommended skill for agents

Install the [graphify](https://pypi.org/project/graphifyy/) skill for your agent tool and use it
before a broad search:

```
/graphify query "how does a command reach the engine?"
/graphify explain "Session"
/graphify path "Document" "Renderer"
```

Refresh after code changes with `/graphify . --update` (code is re-read for free; changed docs cost
tokens) and commit the changed `graphify-out/` files in their own PR, so a feature PR stays small.

## Scope of the current graph

Images (`docs/images`, `assets`) were skipped. Three `.der` test fixtures were skipped as sensitive.
Only the 40 largest communities have names; the rest are `Community N`.
