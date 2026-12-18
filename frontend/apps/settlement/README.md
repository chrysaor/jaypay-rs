# frontend-settlement

The settlement site, a React app that nginx serves as static files, for the staff who run settlement. The browser reaches it, the staff realm of Keycloak and payment-service through the [gateway](../../../docs/services.md#gateway).

## What it does

The site signs staff in to the realm `staff` as the public client `jaypay-settlement-site` with PKCE. A person needs one of the roles `settlement-viewer`, `settlement-operator`, `settlement-manager` and `settlement-admin` and at least one of the groups `finance`, `merchant-operations` and `risk`. Without them the site says what is missing and calls nothing. The roles of the admin console open nothing here.

`src/views.ts` is the registry of the views. Each view names its screen, the lowest role that opens it and the groups that see it, and the menu shows the views that the role and the groups of the person open. A view that the person may not open says so and calls nothing. payment-service holds the same registry in `src/adapter/settlement_site.rs` and checks each request of a route under `/settlement/` itself, see the gateway below. `src/views.test.ts` fails when a screen is not in the registry, when a view, its groups, the role of a route or the order of the roles differ from `settlementSite` of the gateway, when a call of a view matches no route of that view or more than one, when a route is not used, or when a role of the admin console opens a route.

| Page | View | Opens from | Groups |
| --- | --- | --- | --- |
| `/payouts` | payouts | settlement operator | finance, merchant operations |
| `/unpaid-payments` | unpaid-payments | settlement operator | finance, merchant operations |
| `/merchant-reconciliation` | merchant-reconciliation | settlement operator | finance, merchant operations, risk |
| `/reconciliation-schedule` | reconciliation-schedule | settlement viewer | finance |
| `/payout-stop` | payout-stop | settlement viewer | finance, risk |
| `/exports` | exports | settlement manager | finance, merchant operations, risk |
| `/reports` | reports | settlement viewer | finance, merchant operations, risk |

- `/payouts` lists the payouts of a status from `GET /settlement/payouts`, newest first and fifty a page. Newest, Newer and Older move between the pages, and the address keeps the `before` of each page in `trail`, so a link opens the same page; another status starts again at the newest. `/refunds` pages the refunds of a state from `GET /settlement/refunds` the same way. A settlement manager asks the bank again, sends a new attempt, closes a payout that needs review as paid or as not paid, acknowledges a refusal whose money moved, and acknowledges a payout the bank paid after a close without the bank, which needs a reference.
- `/unpaid-payments` lists the paid payments that are not paid out from `GET /settlement/unpaid-payments` with their reason, the oldest first and 50 to a page. The reason chosen and the mark of the page stay in the address, the service counts the payments of each reason, and a new reason opens the oldest page. A settlement manager settles again a payment the ledger refused.
- `/merchant-reconciliation` lists the open mismatches of the reconciliation of each merchant from `GET /settlement/merchant-reconciliation`. A settlement manager reconciles a merchant again.
- `/reconciliation-schedule` shows the schedule of that reconciliation and its changes. A settlement manager changes it.
- `/reports` shows one report at a time: the sales, fees and payouts by merchant and day, the time from payment to settlement, the payables over time, the failed payments, and the ledger by domain and day, for the days, the merchant and the domain asked for. The report, the days, the merchant, the domain and the page are in the address, and each report shows 20 rows a page. They come from the copies that `settlement-clickhouse` makes from PostgreSQL every minute, so each report says as of when it is, in UTC, how long ago that was and which copies it read, and says so when a copy is behind or its last refresh failed. The page lists every copy with its state, the time it was made, its age and its last failure, and reads that list again every 30 seconds. See [Reports of the settlement site](../../../docs/api-contract.md#payment-service).
- `/payout-stop` shows whether payouts are stopped, since when, why, by whom with which reason code and reference, and who lifted the last stop and why, and lists the merchants whose payouts are stopped. A settlement manager stops every payout or those of one merchant with a reason code, a reason and a reference, and lifts a stop in force with a reason.
- `/exports` pages the export record from `GET /settlement/exports`, newest first and fifty a page with the trail of `/payouts`: who exported which list with which filter, how many rows, whether the member ids left whole or masked, and the exports that were refused.

An action that gets no answer, or a 502 or a 504 of the gateway without the answer of a service, says that it is not known whether the server did it, and the site reads its lists again. `src/queryClient.ts` does this for every action.

Each list has an export menu, `src/ExportMenu.tsx`. It downloads every row the filter of the screen selects as CSV, not only the rows shown, says that a download holds up to 50,000 rows and that it is recorded, and shows "Email me the file" switched off, because nothing sends a larger export yet. An export is a `GET` of the view of its list, so the role and the groups that read the list export it, and payment-service decides the columns and the member ids as it does for the list:

- The columns are the fields of the answer of the list under their JSON names, amounts as whole numbers and times as ISO 8601 in UTC. A nested value, the detail and the decisions of an approval, is written as JSON. A payout leaves with `bankAccountLast4`, the last four digits of the account number, in place of the number.
- Below the settlement manager a member id is masked as on the screen.
- The file is UTF-8 with a byte order mark and CRLF line ends, named `<list>-<filter or all>-<UTC time>.csv`. A text cell that starts with `=`, `+`, `-`, `@`, a tab or a carriage return gets `'` in front, so a spreadsheet reads it as text. A number is left as it is.
- A filter that selects more than 50,000 rows answers 400 `EXPORT_TOO_LARGE` with `rows`, the count, `limit` and a message to narrow the filter. payment-service reads at most one row more than the limit of a list and then counts it, and reads the unpaid payments in batches of 5,000, because their reason is worked out after the read.
- payment-service writes a row to `settlement_export` before it sends the file: the staff member, the role, the groups, the view, the list, the filter, the format, `WHOLE` or `MASKED`, `EXPORTED` or `TOO_MANY_ROWS`, the number of rows, the file name and the time. Triggers refuse an update, a delete and a truncate of the table. When the row cannot be written the export answers 500 and sends nothing. A call without `X-JayPay-Staff` answers 403 `STAFF_NOT_NAMED`.

Every action takes a reason code, a reason and, when there is one, a reference, and payment-service records them with the staff member as it did for the admin console. Below the settlement manager the member id of a merchant shows as its first two and last two digits around `••••`, such as `10••••42`, and as `••••` when it has four digits or fewer. payment-service masks it in its answers by the role in `X-JayPay-Staff-Roles`, in `merchantId`, `franchiseId`, `requestMembershipId` and `membershipId`, and the site masks it again.
