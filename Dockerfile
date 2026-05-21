FROM rust:1-bookworm AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY examples examples
COPY assets assets
RUN cargo build --locked --release

FROM debian:bookworm-slim
WORKDIR /app
COPY --from=build /build/target/release/xero-ops /usr/local/bin/xero-ops
COPY examples examples
RUN mkdir /app/data && chown 65532:65532 /app/data
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/xero-ops"]
CMD ["demo"]
