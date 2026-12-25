# お客様向け JayPay ガイド

## customer-sign-up | アカウントを作成するには？

**Sign in to JayPay** で **Create an account** を選び、氏名、メールアドレス、パスワード、住所を入力して **Create account** を押します。パスワードは英大文字、英小文字、数字、記号を含む12文字以上です。登録後に表示される会員IDを控え、登録したメールアドレスとパスワードでサインインしてください。「An account with this email address already exists.」と表示された場合は、登録済みのアカウントでサインインしてください。 [画面の根拠](../../../frontend/apps/web/src/screens/SignUp.tsx) · [追加の根拠](../../../frontend/apps/web/src/screens/SignUp.test.tsx)

## customer-sign-in | サインインするには？エラーが出た場合は？

JayPay の画面で **Sign in** を選び、遷移先でサインインします。**Sign in to JayPay** に戻ったときにエラーが表示されたら、内容を確認し、その画面の **Sign in** からやり直します。サインアウトした状態でショップの決済画面を開くと、先にサインイン画面が開きます。 [画面の根拠](../../../frontend/apps/web/src/screens/SignIn.tsx) · [追加の根拠](../../../frontend/apps/web/README.md)

## customer-bank-account | 銀行口座を登録するには？

**Bank account** を開きます。**Link a bank account** で **Bank name** と **Account number** を入力し、**Link account** を選びます。チャージの前に、**Linked account** に銀行名と **Linked** が表示されていることを確かめてください。口座番号はサインイン済みの画面で扱ってください。 [画面の根拠](../../../frontend/apps/web/src/screens/BankAccount.tsx)

## customer-top-up | ウォレットにチャージするには？

銀行口座を登録して **Wallet** を開きます。**Add money** で1ウォン以上の整数を入力し、**Add money** を選びます。JayPay が登録した銀行口座に引き落としを依頼します。「Asking your bank for {amount}.」は処理中です。「Added {amount} to your wallet.」が出てから残高の増加を確認してください。「Link a bank account first. The money comes from it.」が出たら、**Bank account** で口座を登録してください。 [画面の根拠](../../../frontend/apps/web/src/screens/Wallet.tsx)

## customer-top-up-pending | チャージが処理中、または返金確認中の場合は？

処理中は **Wallet** が続けて状況を確認し、**Add money** は押せません。「The top-up of {amount} failed and its return is still being checked.」はチャージが失敗し、返金を確認中という意味です。「Your bank refused the top-up of {amount} but may have taken the money. We are checking it, and nothing was added yet.」の場合は、銀行口座から引き落とされたか確認中です。再チャージの前に **History** と銀行の明細を見比べ、一致しないときは日時と金額を添えてサポートへ問い合わせてください。 [画面の根拠](../../../frontend/apps/web/src/screens/Wallet.tsx) · [追加の根拠](../../../frontend/apps/web/src/screens/History.tsx)

## customer-amount | 入力できる金額と、残高が足りないときの対処は？

**Add money**、**Send money**、**Pay** の金額には1ウォン以上の整数を入力できます。送信後は画面で処理結果やエラーを確認してください。残高不足で送金や支払いが拒否された場合は、もう一度操作する前に **Wallet** の残高と金額を見直します。チェックアウトでは、表示残高が注文金額を下回ると **Pay** を押せません。 [画面の根拠](../../../frontend/apps/web/src/screens/Wallet.tsx) · [追加の根拠](../../../frontend/apps/web/src/screens/Send.tsx) · [関連する画面](../../../frontend/apps/web/src/screens/Pay.tsx) · [補足](../../../frontend/apps/web/src/screens/Checkout.tsx)

## customer-history | チャージや支払いの履歴はどこで確認できますか？

**History** にチャージ、送金、受取、支払いの金額、日時、結果が新しい順に表示されます。**Older**、**Newer**、**Newest** でページを切り替えます。一部の履歴の取得に失敗しても、取得できた履歴は表示されます。エラーが出た種類の履歴は再度確認してください。 [画面の根拠](../../../frontend/apps/web/src/screens/History.tsx) · [追加の根拠](../../../frontend/apps/web/README.md)

## customer-send-money | JayPay会員や銀行口座へ送金するには？

**Send** を開き、会員宛てなら **JayPay member** を選んで会員IDを入力し、表示された名前を確認します。「This is your own ID. Send money to another member.」と表示されたら、送り先の会員IDを入力してください。銀行口座宛てなら **Bank account** を選んで銀行名と口座番号を入力します。送り先と金額を確認し、**Send money** を選びます。 [画面の根拠](../../../frontend/apps/web/src/screens/Send.tsx)

## customer-transfer-status | 送金の完了やウォレットへの返金はどう確認できますか？

「Sent {amount} to {recipient}.」と表示された送金は完了しています。「The money could not be delivered to {recipient}. {amount} is back in your wallet.」は送金できず、ウォレットに戻った状態です。銀行宛ての送金でウォレットから引かれたものの銀行が確認中と表示された場合は、**History** で結果を確かめ、確定するまで同じ送金を再度行わないでください。 [画面の根拠](../../../frontend/apps/web/src/screens/Send.tsx) · [追加の根拠](../../../frontend/apps/web/src/screens/History.tsx)

## customer-pay-merchant | JayPayから加盟店へ支払うには？

**Pay** を開き、**Find a merchant** に加盟店名を入力して **Merchant** で選びます。同じ名前の加盟店があれば一覧のIDを確認します。金額を入力して **Pay** を選ぶと、承認後に **Payment approved** と支払いID、金額、加盟店が表示されます。後で結果を確認するときは **History** を開きます。 [画面の根拠](../../../frontend/apps/web/src/screens/Pay.tsx) · [追加の根拠](../../../frontend/apps/web/src/screens/History.tsx)

## customer-checkout | ショップの注文をJayPayの決済画面で支払うには？

ショップで **Pay with JayPay** を選び、求められた場合はサインインします。JayPay の画面で **Order**、**Amount**、**Your balance** を確かめてから **Pay** を選びます。残高が足りず決済が有効な場合は **Add money to your wallet** でチャージし、有効期限までに決済画面を開き直します。**Payment approved** が表示され、戻り先がある場合は **Return to the shop** を選ぶか自動で戻るのを待ちます。ショップが支払い状況を確認します。 [画面の根拠](../../../frontend/apps/shop/src/screens/Shop.tsx) · [追加の根拠](../../../frontend/apps/web/src/screens/Checkout.tsx)

## customer-checkout-errors | 決済の期限切れや、ショップで支払いを確認できない場合は？

「This checkout expired before it was paid. Return to the shop and order again.」が表示されたら、ショップに戻って新しい決済を開きます。支払い済みの決済画面には支払いIDが表示されます。ショップで「We do not know yet whether the order is paid」と表示された場合は、再注文の前に **Ask again** で現在の注文を確認します。ショップが JayPay に支払いを確認すると **Order complete** が表示されます。 **Pay again** は別の注文を作成します。「The order is not paid」（`PENDING`）でも表示されます。元の注文を確認し、セッションが `OPEN` の間や結果が不明な間は再決済しないでください。`FAILED` または `EXPIRED` を確認してから再注文します。 [画面の根拠](../../../frontend/apps/web/src/screens/Checkout.tsx) · [追加の根拠](../../../frontend/apps/shop/src/screens/Return.tsx)

## customer-partner-sign-in | パートナーサイトでJayPayアカウントのサインインを試すには？

パートナーのテストサイトで **Sign in with your JayPay account** を開き、試す方式に合わせて **Sign in over OIDC** または **Sign in over SAML** を選びます。成功すると **Signed in over OIDC** または **Signed in over SAML** と **Claims in the ID token** の表が表示されます。**Not sent** は該当クレームが送信されていない状態です。テストの共有時にクレームの値は伏せてください。 [画面の根拠](../../../frontend/apps/partner/src/screens/SignIn.tsx) · [追加の根拠](../../../frontend/apps/partner/src/screens/Claims.tsx)
