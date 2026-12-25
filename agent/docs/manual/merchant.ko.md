# JayPay 가맹점 매뉴얼

## merchant-get-started | 쇼핑몰에서 JayPay 결제를 시작하려면?

JayPay 담당자가 가맹점용 법인 계정을 설정합니다. JayPay 사이트에 해당 계정으로 로그인하고 **Merchant**를 여세요. 개발자 사이트의 **Take a payment**에서 연동 흐름을 확인할 수 있습니다. **Your keys and payments**는 로그인이 필요한 가맹점 콘솔의 **API keys**, **Payments**, **Refunds**, **Webhooks**, **Statement**로 연결됩니다. 데모 쇼핑몰의 **Pay with JayPay**로 결제 화면으로 이동하는 과정을 확인할 수 있습니다. 연동을 시작하려면 쇼핑몰 서버에 `CHECKOUT` 권한을 가진 키를 준비하세요. [개발자 가이드](../../../frontend/apps/developers/src/pages/Start.tsx) · [콘솔 링크](../../../frontend/apps/developers/src/pages/Account.tsx) · [데모 쇼핑몰](../../../frontend/apps/shop/src/screens/Shop.tsx)

## merchant-api-key | 결제 API 키를 쓰는데 401이나 403이 나오는 이유는?

`/merchant/api-keys`의 **API keys**에서 `CHECKOUT` 권한으로 키를 발급하세요. 키가 표시될 때 쇼핑몰 서버 환경에 저장합니다. 이후 목록에서는 접두사와 키 ID 같은 식별 정보가 보입니다. 서버에서 `Authorization: Bearer` 헤더로 전송하세요. 401 `INVALID_API_KEY`가 나오면 등록되지 않았거나 폐기된 키인지 확인하세요. 403 `API_KEY_SCOPE_MISSING`은 필요한 권한이 없다는 뜻입니다. 정상 교체 시 새 키를 발급해 서버에 배포하고 결제를 확인한 뒤 기존 키를 폐기합니다. 유출이 의심되면 즉시 폐기하세요. 브라우저 번들, 소스, 로그에 키를 넣지 마세요. 외부 가맹점 게이트웨이는 체크아웃 세션 경로 두 개를 제공합니다. 환불과 웹훅은 로그인한 콘솔에서 관리합니다. [API 키 가이드](../../../frontend/apps/developers/src/pages/ApiKeys.tsx) · [게이트웨이 경로](../../../deploy/charts/gateway/values.yaml) · [오류 목록](../../../docs/errors.md)

## merchant-open-session | 체크아웃 세션을 만들고 고객을 JayPay로 보내려면?

쇼핑몰 서버의 상품 가격으로 합계를 계산합니다. `orderId`, `amount`, `orderName`, `returnUrl`을 담아 `POST /checkout/sessions`를 호출하세요. 금액은 1원에서 10,000,000원 사이의 정수입니다. 주문 ID는 영문, 숫자, 하이픈, 밑줄을 써서 1~64자로 만듭니다. 응답의 `sessionId`를 주문에 저장한 후 JayPay의 `/checkout/{sessionId}`로 고객을 이동시킵니다. 고객은 JayPay에서 로그인하고 결제를 승인합니다. 400 `INVALID_RETURN_URL`가 나오면 쇼핑몰로 돌아오는 주소를 확인하세요. 평소에는 `https`를 쓰고 로컬 개발 시 API에 `http://localhost`나 `http://127.0.0.1`을 사용할 수 있습니다. [세션 명세](../../../frontend/apps/developers/src/reference.ts) · [API 계약](../../../docs/api-contract.md) · [오류 목록](../../../docs/errors.md)

## merchant-checkout-retry | ORDER_ID_REUSED, 타임아웃, 429는 어떻게 처리하나요?

최초 요청 값을 보관하세요. 통신 장애나 서버 오류로 결과를 모르면 `orderId`, `amount`, `orderName`, `returnUrl`을 모두 그대로 보내세요. 409 `ORDER_ID_REUSED`는 같은 주문 ID에 다른 값으로 만든 세션이 있다는 뜻입니다. 오류 메시지는 “This orderId already has a checkout session with another amount, orderName or returnUrl.”입니다. 원래 주문 기록부터 확인하세요. 결제 결과가 불확실하면 같은 세션을 조회한 다음에 새 주문을 검토하세요. 외부 가맹점 게이트웨이의 제한은 주소 하나당 분당 120건입니다. 429가 나오면 기다렸다가 재시도하세요. 코드는 HTTP 상태와 JSON `error`로 분기하고, `message`는 화면에 표시하세요. 진단 로그에 인증 헤더를 넣지 마세요. [오류 목록](../../../docs/errors.md) · [개발자 사이트 오류 화면](../../../frontend/apps/developers/src/pages/Errors.tsx) · [게이트웨이 제한](../../../deploy/charts/gateway/values.yaml)

## merchant-confirm-payment | 고객이 쇼핑몰로 돌아오면 결제 완료인가요?

JayPay는 `returnUrl`에 `sessionId`를 붙여 고객을 돌려보냅니다. 돌아온 ID가 주문에 저장한 세션 ID와 같은지 확인하고 서버에서 키로 `GET /checkout/sessions/{sessionId}`를 호출하세요. 세션이 같고 `status`가 `PAID`이며 주문 ID와 금액도 맞을 때 주문을 이행하세요. `OPEN`이면 승인 대기입니다. `FAILED` 또는 `EXPIRED`이면 그 세션이 끝난 상태입니다. 승인하지 않은 세션은 15분 후 만료됩니다. 고객이 돌아오지 않아도 나중에 같은 세션을 조회하세요. 현재 웹훅은 환불을 알립니다. 체크아웃 결제 완료는 세션을 읽어 확인합니다. `paymentStatus=SETTLED`는 가맹점 지급 완료를 의미하고 세션의 `status=PAID`와는 별개입니다. [체크아웃 SDK 가이드](../../../frontend/packages/checkout/README.md) · [API 계약](../../../docs/api-contract.md)

## merchant-demo-return | 데모 쇼핑몰에 “We do not know yet whether the order is paid”가 나오면?

돌아온 화면에서 **Ask again**을 눌러 같은 주문과 세션을 확인하세요. `PAYMENT_NOT_CONFIRMED`는 503 응답이며 이 응답만으로 현재 결제 결과를 알 수 없습니다. 쇼핑몰의 메시지는 “JayPay did not say whether the order is paid. Ask again.”입니다. `Retry-After`가 있으면 그 시간을 따르세요. “Nothing to confirm”은 돌아온 주소에 사용할 수 있는 주문 또는 세션 정보가 없다는 뜻입니다. 원래 주문을 확인하세요. **Pay again**은 새 주문을 만들며 “The order is not paid”(`PENDING`) 화면에도 표시됩니다. 원래 주문을 먼저 확인하세요. 세션이 `OPEN`이거나 결과가 불확실하면 다시 결제하지 마세요. `FAILED` 또는 `EXPIRED`를 확인한 뒤에만 새로 주문하세요. “Order complete”와 **See your orders**는 결제를 확인한 후 표시됩니다. [쇼핑몰 복귀 화면](../../../frontend/apps/shop/src/screens/Return.tsx) · [쇼핑몰 서버 메시지](../../../backend/services/shop-server/src/adapter/web.rs) · [오류 목록](../../../docs/errors.md)

## merchant-sdk | 서버와 브라우저에서 @jaypay/checkout을 어떻게 쓰나요?

Node 24 이상인 서버에서 `@jaypay/checkout/server`의 `createSession`, `findSession`, `paidFor`, `webhookIsGenuine`을 사용하세요. `paidFor`는 `PAID`, 주문 ID, 금액을 비교합니다. 세션을 조회하기 전에 돌아온 ID를 저장해 둔 ID와 비교하세요. 브라우저에서는 `@jaypay/checkout`의 `checkoutUrl`, `redirectToCheckout`, `returnedSessionId`를 사용합니다. SDK와 예제는 프론트엔드 워크스페이스에 있으며 패키지는 아직 공개 배포되지 않았습니다. `UNREACHABLE`은 10초 안에 응답이 없거나 연결이 되지 않았다는 뜻입니다. 세션 생성의 결과가 불확실하면 요청을 그대로 재시도하세요. `INVALID_RESPONSE`가 나오면 서비스를 확인하고 저장된 주문과 응답을 대조한 후 주문을 이행하세요. [SDK 가이드와 예제](../../../frontend/packages/checkout/README.md)

## merchant-find-payment | 결제 내역을 찾고 수수료와 지급을 대조하려면?

**Payments**에서 **First day**, **Last day**를 지정하고 **Show**를 누르면 기간별 내역을 볼 수 있습니다. 주문 번호를 알고 있으면 **Order id**에 입력하고 **Find**를 누르세요. 주문 ID는 전체 기간을 대상으로 검색합니다. 체크아웃을 거치지 않은 직접 결제에는 체크아웃 주문 ID가 없습니다. 결제 ID를 붙여 넣고 **Open the payment**를 누르면 세부 내역이 열립니다. **Statement**의 **Download CSV**로 최대 31일의 매출, 수수료, 환불 내역을 받을 수 있습니다. 매출은 결제 요청일, 환불은 성공일이 기준입니다. 결제 상세를 주문 기록과 CSV에 대조하세요. [결제 화면](../../../frontend/apps/web/src/merchant/Payments.tsx) · [결제 상세](../../../frontend/apps/web/src/merchant/PaymentDetail.tsx) · [명세서 화면](../../../frontend/apps/web/src/merchant/StatementScreen.tsx)

## merchant-request-refund | 환불을 요청하고 진행 상태를 확인하려면?

**Refunds**의 **Refund settings**부터 확인합니다. **Ask for a refund**에 결제 ID, 원 단위 환불액, 사유, 필요한 경우 메모를 입력하고 **Ask for the refund**를 누르세요. “No payment of yours has this id.”가 나오면 **Payments**에서 가맹점의 결제 ID를 확인하세요. 콘솔은 `POST /payments/{paymentId}/refunds`를 사용합니다. 같은 화면에서 오류가 난 뒤 입력을 그대로 다시 제출하면 같은 멱등성 키를 씁니다. 결과가 불확실하면 새로 요청하기 전에 환불 기록을 확인하세요. 설정한 일일 한도를 넘으면 `AWAITING_APPROVAL`이 표시될 수 있습니다. **Refunds**에서 진행 상태를 읽고 `SUCCEEDED`이면 환불이 완료된 상태입니다. [환불 화면](../../../frontend/apps/web/src/merchant/Refunds.tsx) · [콘솔 API 클라이언트](../../../frontend/apps/web/src/api/merchant.ts) · [API 계약](../../../docs/api-contract.md)

## merchant-refund-states | 환불이 AWAITING_APPROVAL 또는 REFUSED로 표시되는 이유는?

**Refunds**에서 상태를 확인하세요. `REQUESTED`는 환불 요청이 접수됐고, `AWAITING_APPROVAL`은 JayPay 운영자의 결정을 기다린다는 뜻입니다. API는 승인 필요 사유로 `DAILY_AMOUNT_LIMIT` 또는 `DAILY_COUNT_LIMIT`를 반환할 수 있습니다. `REFUSED`인 경우 `REFUND_WINDOW_EXPIRED`, `REFUNDS_DISABLED`, `REFUNDABLE_AMOUNT_CHANGED` 같은 거절 사유를 살펴보세요. 다시 요청하기 전에 거절 이유와 결제 내역을 확인하세요. `NO_WALLET_TO_RECEIVE`는 구매자의 지갑에 환불 금액을 넣지 못한 상태입니다. 결제 ID와 환불 ID를 준비해 JayPay에 문의하세요. `SUCCEEDED`는 완료 상태입니다. [환불 화면](../../../frontend/apps/web/src/merchant/Refunds.tsx) · [환불 API 계약](../../../docs/api-contract.md) · [환불 상태](../../../docs/flow-states.md)

## merchant-webhook-setup | 환불 웹훅을 안전하게 받으려면?

**Webhooks**의 **Add a webhook endpoint**에서 외부에 공개된 `https` 수신 주소를 등록하세요. 표시된 서명용 비밀값을 서버에 보관합니다. 서명된 JSON POST의 이벤트는 `refund.created`, `refund.awaiting_approval`, `refund.succeeded`, `refund.refused`입니다. JSON 파싱 전에 수신한 원본 본문과 `JayPay-Signature`를 SDK의 `webhookIsGenuine`에 전달합니다. SDK는 서명 시간과 현재 시각의 차이가 5분 이내인지 검사합니다. 비밀값을 교체하고 24시간 동안은 이전 값과 새 값의 서명이 함께 전송됩니다. 그 시간 안에 수신 서버를 새 값으로 교체하세요. [웹훅 가이드](../../../frontend/apps/developers/src/pages/Webhooks.tsx) · [SDK 가이드](../../../frontend/packages/checkout/README.md) · [웹훅 화면](../../../frontend/apps/web/src/merchant/Webhooks.tsx)

## merchant-webhook-retry | 웹훅이 중복되거나 순서가 바뀌거나 배달에 실패하면?

처리한 `JayPay-Event-Id`를 지속적으로 보관하세요. 동시에 도착하거나 수신 서버가 재시작해도 같은 처리를 두 번 적용하지 않도록 구성합니다. 정상 처리 또는 처리 완료가 확인된 이벤트에는 2xx로 응답하세요. 이벤트가 다른 순서로 도착하면 현재 환불 기록을 확인합니다. JayPay는 응답을 10초간 기다립니다. 타임아웃 또는 2xx가 아닌 응답에는 30초 뒤 재시도하고 간격을 최대 1시간까지 두 배로 늘립니다. 12번째 실패로 자동 재시도가 종료됩니다. **Webhooks**의 **Deliveries**에서 배달 상태를 확인하고 수신 문제를 해결한 뒤 다시 보낼 수 있습니다. [웹훅 가이드](../../../frontend/apps/developers/src/pages/Webhooks.tsx) · [웹훅 화면](../../../frontend/apps/web/src/merchant/Webhooks.tsx)
