# usi-json-api

JSON API over WSS for the [USI将棋](https://github.com/takumi3488/usi-shogi) GUI, running server-registered USI engines.
See [`docs/api.md`](docs/api.md) for the HTTP, WebSocket, and configuration contract.
Run locally with `USI_JSON_API_TOKEN=<16+ chars> USI_JSON_API_CONFIG=config.example.toml cargo run`.

## Engine

Engines are not part of this repository or the image. The home cluster runs YaneuraOu built on the node from [yaneurao/YaneuraOu](https://github.com/yaneurao/YaneuraOu) commit `9433dd3f5966502b94d9dd0600a206b5dd7b142c` (the same commit CI uses for the real-engine E2E):

```sh
make -C source -j"$(nproc)" normal YANEURAOU_EDITION=YANEURAOU_ENGINE_MATERIAL TARGET_CPU=AVX2 COMPILER=g++
```

The binary sits at `/home/takumi/k8s-mnt/usi-json-api/yaneuraou/YaneuraOu-by-gcc` on the node (mode 0755, owned by the node user, runnable as UID 65532), with `SOURCE.txt` recording the commit, and is mounted into the pod at `/engines/yaneuraou`. It is used only on our own server, not distributed.
