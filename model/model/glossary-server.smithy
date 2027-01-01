$version: "2"

// glossary-server の API の定義。server の骨（crates/glossary-server-sdk/）を、ここから ci/gen.sh で作る。
// 呼ぶ側（CLI・画面）の client も、この定義から作る（画面は release の tag の定義から）。
// 用語集と用語の操作は、後の段で足す。
namespace dev.glossaryserver

use aws.protocols#restJson1
use smithy.test#httpRequestTests
use smithy.test#httpResponseTests

/// 用語集の正本を持つサーバー。
///
/// - URL は `http://127.0.0.1:8815/`。
/// - 受けるのは、`Host` が 127.0.0.1・localhost の要求だけ。`Origin` の付いた書く要求も断る（どちらも 403）。
/// - 本文を読めない時は、どの操作も 400（型は `SerializationException`）。
/// - 本文は 4 MiB まで（413）。5 秒で答えられなければ 503。
/// - 誤りの答えは、header `X-Amzn-Errortype` に型の名、本文に `{"message": …}`。
@restJson1
@title("glossary-server")
service GlossaryServer {
    version: "2027-01-01"
    operations: [
        GetHealth
    ]
    errors: [
        Forbidden
        PayloadTooLarge
        InternalError
        Unavailable
    ]
}

// ---- 共通の形 ----

/// 時刻（RFC 3339）。
@timestampFormat("date-time")
timestamp DateTime

// ---- 誤り ----

/// 受けない要求（`Host` が 127.0.0.1・localhost でない要求・browser の中のページからの書く要求）。どの操作の前でも効く。
@error("client")
@httpError(403)
structure Forbidden {
    @required
    message: String
}

/// 本文が上限より大きい。どの操作の前でも効く。
@error("client")
@httpError(413)
structure PayloadTooLarge {
    @required
    message: String
}

/// server の中で失敗した。訳は server の記録に書き、答えの `message` は決まった字にする。
@error("server")
@httpError(500)
structure InternalError {
    @required
    message: String
}

/// 混んでいる・時間がかかりすぎた。少し待って送り直す。
@error("server")
@httpError(503)
@retryable
structure Unavailable {
    @required
    message: String
}

// ---- 動いているか ----

/// 動いているかと、glossary-server の今の時刻。ほかのサービス（IdP・authzdesk）が動いているかは見ない。
// 試験の例の id は、ほかの repo の定義と 1 度に build する所（呼ぶ側の client の生成）で重ならないよう、頭に GlossaryServer を付ける。
@readonly
@http(method: "GET", uri: "/healthz")
@httpRequestTests([
    {
        id: "GlossaryServerGetHealthRequest"
        documentation: "本文も引数も無い"
        protocol: restJson1
        method: "GET"
        uri: "/healthz"
    }
])
@httpResponseTests([
    {
        id: "GlossaryServerGetHealthResponse"
        documentation: "状態・バージョン・今の時刻を返す"
        protocol: restJson1
        code: 200
        headers: { "Content-Type": "application/json" }
        body: """
            {"status":"ok","version":"0.1.0","now":"2026-12-26T00:00:00Z"}"""
        bodyMediaType: "application/json"
        params: { status: "ok", version: "0.1.0", now: 1798243200 }
    }
])
@tags(["動いているか"])
operation GetHealth {
    input := {}

    output := {
        /// いつも `ok`。
        @required
        status: String

        /// glossary-server のバージョン。
        @required
        version: String

        /// glossary-server の今の時刻。
        @required
        now: DateTime
    }
}
