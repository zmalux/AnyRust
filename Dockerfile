FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release -p anyrust-server

FROM debian:bookworm-slim
COPY --from=build /src/target/release/anyrust-server /usr/local/bin/
ENV ANYRUST_DATA=/data
VOLUME /data
EXPOSE 21710/udp 21711/udp
CMD ["anyrust-server"]
