FROM golang:1.22-alpine AS builder

WORKDIR /app

COPY go.mod go.sum ./
RUN go mod download

COPY . .
RUN CGO_ENABLED=0 go build -o bin/worker ./cmd/worker \
    && CGO_ENABLED=0 go build -o bin/start ./cmd/start \
    && CGO_ENABLED=0 go build -o bin/signal ./cmd/signal \
    && CGO_ENABLED=0 go build -o bin/query ./cmd/query

FROM alpine:3.20

RUN apk add --no-cache ca-certificates

WORKDIR /app
COPY --from=builder /app/bin/worker /app/bin/start /app/bin/signal /app/bin/query ./

CMD ["./worker"]
