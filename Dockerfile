# SPDX-FileCopyrightText: Copyright (C) 2026 Tern Labs
# SPDX-License-Identifier: Apache-2.0
#
# rf-channel: the ZMQ sample broker between a gNB and its UEs.
#
#   build stage   rustc + cargo from the distro, links the system libzmq
#   test stage    `make test` runs cargo test here (no Rust on hosts)
#   runtime       the binary + libzmq5 + python3-zmq, so that test scripts
#                 can `docker exec` python3 with pyzmq

ARG OS_VERSION=26.04
FROM ubuntu:$OS_VERSION AS build
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        cargo rustc libzmq3-dev ca-certificates \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
# dependencies first, so a source edit does not refetch crates
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs \
    && cargo build --release --locked && rm -rf src
COPY src src
# The build id: a hash of the sources, printed in the start lines
# (docs/CONTRACT.md), so a script can check which sources a running
# broker was built from.
RUN id=$(find Cargo.toml Cargo.lock src -type f | LC_ALL=C sort \
           | xargs sha256sum | sha256sum | cut -c1-12) \
    && echo "$id" > build-id \
    && touch src/main.rs \
    && BROKER_BUILD_ID=$id cargo build --release --locked

FROM build AS test
RUN cargo test --release --locked

FROM ubuntu:$OS_VERSION
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        libzmq5 python3-zmq \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /src/target/release/rf-channel /usr/local/bin/rf-channel
COPY --from=build /src/build-id /usr/local/share/rf-channel/build-id
ENTRYPOINT ["/usr/local/bin/rf-channel"]
