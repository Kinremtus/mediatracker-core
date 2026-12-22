# Chef stage: installs cargo-chef (used in planner + builder)
FROM rust:1.95-slim-bookworm AS chef
RUN cargo install cargo-chef --locked --version 0.1.78
WORKDIR /app

# Planner stage: produces a recipe.json from Cargo.toml/Cargo.lock
FROM chef AS planner
COPY Cargo.toml Cargo.lock ./
COPY crates/api-types/Cargo.toml crates/api-types/
RUN mkdir -p src crates/api-types/src && \
    echo "fn main() {}" > src/main.rs && \
    touch crates/api-types/src/lib.rs
RUN cargo chef prepare --recipe-path recipe.json
RUN rm -rf src crates

# Builder stage: cooks deps from recipe, then builds the real app on top
FROM chef AS builder
COPY --from=planner /app/recipe.json recipe.json
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    cargo chef cook --release --recipe-path recipe.json
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/app/target \
    cargo build --release --bin mediatracker --bin healthcheck && \
    cp /app/target/release/mediatracker /app/mediatracker && \
    cp /app/target/release/healthcheck /app/healthcheck && \
    cargo test --release --lib

# Runtime stage: distroless - no shell, no apt, no curl
FROM gcr.io/distroless/cc:nonroot
WORKDIR /app
COPY --from=builder --chown=65532:65532 /app/mediatracker /app/mediatracker
COPY --from=builder --chown=65532:65532 /app/healthcheck /app/healthcheck
# Prebuilt SPA bundle (index.html + pkg/*) is staged into the build context.
COPY --from=builder --chown=65532:65532 /app/spa /app/spa
COPY --from=builder --chown=65532:65532 /app/migrations /app/migrations
EXPOSE 8080
CMD ["./mediatracker"]
