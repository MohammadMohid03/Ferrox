# solana-test-validator from the official Agave release, with the Ferrox
# program preloaded at its fixed id. Localnet only.

FROM debian:bookworm-slim
ARG AGAVE_VERSION=v4.4.2
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl bzip2 \
 && rm -rf /var/lib/apt/lists/* \
 && curl -fsSL "https://github.com/anza-xyz/agave/releases/download/${AGAVE_VERSION}/solana-release-x86_64-unknown-linux-gnu.tar.bz2" \
    | tar -xj -C /opt \
 && /opt/solana-release/bin/solana-test-validator --version
ENV PATH="/opt/solana-release/bin:${PATH}"
WORKDIR /ledger
EXPOSE 8899 8900
# The program binary is mounted at /program (see docker-compose.yml).
# Agave requires the first --bind-address to be a real interface address
# (0.0.0.0 makes gossip panic), so bind to the container's own IP; Docker
# port publishing and the compose network both reach it there.
ENTRYPOINT ["sh", "-c", "exec solana-test-validator --reset --quiet --ledger /ledger \
  --bind-address \"$(hostname -i | cut -d' ' -f1)\" --rpc-port 8899 \
  --bpf-program 859smdS7G9dyi9vPuwBVJTZQnAij4tB5cPZko9RabHu5 /program/ferrox_clob.so"]
