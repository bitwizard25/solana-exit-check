# Build stage
FROM rust:1-slim-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY static ./static
RUN cargo build --release

# Run stage: small image with TLS root certificates
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /app/target/release/exit-check /usr/local/bin/exit-check
RUN useradd --system app
USER app
ENV PORT=8080
EXPOSE 8080
CMD ["exit-check", "serve"]
