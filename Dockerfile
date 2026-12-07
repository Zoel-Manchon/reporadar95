# syntax=docker/dockerfile:1
FROM rust:1-slim AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY static ./static
RUN cargo build --release --locked

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /app/target/release/reporadar95 /reporadar95
ENV REPORADAR_ADDR=0.0.0.0:7095
EXPOSE 7095
ENTRYPOINT ["/reporadar95"]
