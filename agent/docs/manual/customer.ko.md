# JayPay 고객 매뉴얼

## customer-sign-up | JayPay 계정은 어떻게 만들어요?

**Sign in to JayPay**에서 **Create an account**를 선택해 이름, 이메일, 비밀번호, 주소를 입력하고 **Create account**를 누르세요. 비밀번호는 영문 대문자와 소문자, 숫자, 기호를 각각 포함한 12자 이상이어야 합니다. 등록 후 화면에 표시되는 회원 ID를 확인하고 등록한 이메일과 비밀번호로 로그인하세요. “An account with this email address already exists.”가 나오면 이미 등록된 계정으로 로그인하세요. [화면 근거](../../../frontend/apps/web/src/screens/SignUp.tsx) · [추가 근거](../../../frontend/apps/web/src/screens/SignUp.test.tsx)

## customer-sign-in | 로그인하려면 어떻게 해요? 오류가 나면요?

JayPay 화면에서 **Sign in**을 선택한 뒤 열린 로그인 페이지에서 진행하세요. **Sign in to JayPay** 화면으로 돌아왔는데 오류가 표시되면 문구를 확인하고 화면의 **Sign in**을 눌러 다시 시작하세요. 로그아웃 상태에서 쇼핑몰 결제 화면을 열면 먼저 로그인 화면이 열립니다. [화면 근거](../../../frontend/apps/web/src/screens/SignIn.tsx) · [추가 근거](../../../frontend/apps/web/README.md)

## customer-bank-account | 은행 계좌는 어떻게 연결해요?

**Bank account** 화면의 **Link a bank account**에서 **Bank name**과 **Account number**를 입력하고 **Link account**를 누르세요. 충전 전에 **Linked account** 카드의 은행과 **Linked** 표시를 확인하세요. 계좌번호는 로그인한 사이트 화면에서만 다루세요. [화면 근거](../../../frontend/apps/web/src/screens/BankAccount.tsx)

## customer-top-up | 지갑에 돈을 어떻게 충전해요?

은행 계좌를 연결한 뒤 **Wallet**을 열고 **Add money**에 1원 이상의 정수 금액을 입력해 **Add money**를 누르세요. JayPay가 연결된 은행 계좌에 출금을 요청합니다. “Asking your bank for {amount}.”는 처리 중이라는 뜻이에요. “Added {amount} to your wallet.”이 나온 뒤 늘어난 잔액을 확인하세요. “Link a bank account first. The money comes from it.”이 나오면 **Bank account**에서 계좌를 먼저 연결하세요. [화면 근거](../../../frontend/apps/web/src/screens/Wallet.tsx)

## customer-top-up-pending | 충전이 처리 중이거나 환급을 확인 중이면 어떻게 해요?

처리 중에는 **Wallet**이 계속 결과를 확인하고 **Add money**를 누를 수 없어요. “The top-up of {amount} failed and its return is still being checked.”는 충전 실패 후 환급을 확인 중이라는 뜻입니다. “Your bank refused the top-up of {amount} but may have taken the money. We are checking it, and nothing was added yet.”는 은행에서 출금했는지 확인 중이라는 뜻이에요. 다시 충전하기 전에 **History**와 은행 거래 내역을 대조하고, 기록이 다르면 시간과 금액을 적어 지원팀에 문의하세요. [화면 근거](../../../frontend/apps/web/src/screens/Wallet.tsx) · [추가 근거](../../../frontend/apps/web/src/screens/History.tsx)

## customer-amount | 어떤 금액을 입력할 수 있어요? 잔액이 부족하면요?

**Add money**, **Send money**, **Pay**의 금액에는 1원 이상의 정수를 넣을 수 있습니다. 요청을 보낸 후 처리 결과나 오류를 화면에서 확인하세요. 잔액 부족으로 결제나 송금이 거절되면 다시 시도하기 전에 **Wallet** 잔액과 요청 금액을 확인하세요. 체크아웃 화면에서는 표시 잔액이 주문 금액보다 적으면 **Pay**를 누를 수 없어요. [화면 근거](../../../frontend/apps/web/src/screens/Wallet.tsx) · [추가 근거](../../../frontend/apps/web/src/screens/Send.tsx) · [관련 화면](../../../frontend/apps/web/src/screens/Pay.tsx) · [참고](../../../frontend/apps/web/src/screens/Checkout.tsx)

## customer-history | 충전이나 결제 내역을 어디서 확인해요?

**History**에서 충전, 보낸 송금, 받은 송금, 결제의 금액과 시간, 결과를 최신순으로 볼 수 있어요. **Older**, **Newer**, **Newest**로 페이지를 이동하세요. 일부 내역을 가져오지 못해도 가져온 내역은 표시될 수 있습니다. 오류가 표시된 내역은 다시 확인하세요. [화면 근거](../../../frontend/apps/web/src/screens/History.tsx) · [추가 근거](../../../frontend/apps/web/README.md)

## customer-send-money | JayPay 회원이나 은행 계좌로 돈을 어떻게 보내요?

**Send** 화면에서 **JayPay member**를 선택해 받을 사람의 회원 ID를 입력하고 표시된 이름을 확인하세요. “This is your own ID. Send money to another member.”가 보이면 받는 사람의 회원 ID로 바꾸세요. 은행 계좌에 보낼 때는 **Bank account**를 선택하고 은행 이름과 계좌번호를 입력하세요. 받는 사람과 금액이 맞는지 확인한 뒤 **Send money**를 누르세요. [화면 근거](../../../frontend/apps/web/src/screens/Send.tsx)

## customer-transfer-status | 송금이 완료됐거나 돈이 지갑으로 돌아왔는지 어떻게 알아요?

“Sent {amount} to {recipient}.”는 송금이 완료되었다는 뜻이에요. “The money could not be delivered to {recipient}. {amount} is back in your wallet.”은 전송하지 못한 돈이 지갑으로 돌아왔다는 뜻이에요. 지갑에서 돈이 빠졌지만 은행이 확인 중이라고 나오면 **History**에서 결과를 보고, 확인되기 전까지 같은 송금을 다시 시작하지 마세요. [화면 근거](../../../frontend/apps/web/src/screens/Send.tsx) · [추가 근거](../../../frontend/apps/web/src/screens/History.tsx)

## customer-pay-merchant | JayPay에서 가맹점에 어떻게 결제해요?

**Pay** 화면의 **Find a merchant**에서 이름을 검색하고 **Merchant**에서 가맹점을 선택하세요. 이름이 같으면 선택지에 표시된 ID를 확인하세요. 금액을 입력하고 **Pay**를 누릅니다. 승인되면 **Payment approved**와 결제 ID, 금액, 가맹점이 표시돼요. 나중에 결과를 확인하려면 **History**를 여세요. [화면 근거](../../../frontend/apps/web/src/screens/Pay.tsx) · [추가 근거](../../../frontend/apps/web/src/screens/History.tsx)

## customer-checkout | 쇼핑몰 주문을 JayPay 결제 화면에서 어떻게 결제해요?

쇼핑몰에서 **Pay with JayPay**를 누르고 필요하면 로그인하세요. JayPay 결제 화면에 나오는 **Order**, **Amount**, **Your balance**를 확인한 뒤 **Pay**를 누르세요. 결제 화면이 유효한데 잔액이 부족하면 **Add money to your wallet**에서 충전하고 만료 전에 기존 결제 화면을 다시 여세요. **Payment approved**가 표시되고 돌아갈 주소가 있으면 **Return to the shop**을 누르거나 자동으로 돌아갈 때까지 기다리세요. 쇼핑몰에서 결제 상태를 확인합니다. [화면 근거](../../../frontend/apps/shop/src/screens/Shop.tsx) · [추가 근거](../../../frontend/apps/web/src/screens/Checkout.tsx)

## customer-checkout-errors | 결제 화면이 만료되거나 쇼핑몰이 결제 여부를 아직 확인하지 못하면요?

“This checkout expired before it was paid. Return to the shop and order again.”이 표시되면 쇼핑몰로 돌아가 새 결제 화면을 열어야 합니다. 이미 결제된 화면에는 결제 ID가 표시돼요. 쇼핑몰에서 “We do not know yet whether the order is paid”가 보이면 재주문 전에 **Ask again**으로 기존 주문 상태를 확인하세요. 쇼핑몰이 JayPay에 결제를 확인하면 **Order complete**가 표시됩니다. **Pay again**은 새 주문을 만들며 “The order is not paid”(`PENDING`) 화면에도 표시됩니다. 원래 주문을 먼저 확인하세요. 세션이 `OPEN`이거나 결과가 불확실하면 다시 결제하지 마세요. `FAILED` 또는 `EXPIRED`를 확인한 뒤에만 새로 주문하세요. [화면 근거](../../../frontend/apps/web/src/screens/Checkout.tsx) · [추가 근거](../../../frontend/apps/shop/src/screens/Return.tsx)

## customer-partner-sign-in | 파트너 사이트에서 JayPay 계정 로그인을 어떻게 테스트해요?

파트너 테스트 사이트의 **Sign in with your JayPay account** 아래에서 확인하려는 방식에 따라 **Sign in over OIDC** 또는 **Sign in over SAML**을 선택하세요. 로그인하면 **Signed in over OIDC** 또는 **Signed in over SAML**과 **Claims in the ID token** 표가 나옵니다. **Not sent**는 해당 클레임이 전달되지 않았다는 뜻이에요. 테스트 결과를 공유할 때는 클레임 값을 가리세요. [화면 근거](../../../frontend/apps/partner/src/screens/SignIn.tsx) · [추가 근거](../../../frontend/apps/partner/src/screens/Claims.tsx)
