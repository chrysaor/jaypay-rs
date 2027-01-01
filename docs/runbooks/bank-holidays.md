# List the holidays of the banks

payment-service computes the day a merchant is paid from the days the banks in Korea are open, decision [0291](../decisions/archive/0.23.0/0291-a-merchant-is-paid-once-a-banking-day-by-one-transfer-for-many-payments.md), and the ledger counts by them how long a refused or cancelled batch waits for statements before its [holds can be released](../api-contract.md#post-ledgerpayout-progressbatchesbatchidhold-release). The holidays of a year are a file in `backend/libs/business-zone/src/banking_days/`. The [batches of the payouts](../flow-states.md#batches-of-the-payouts-in-payment-service) pay by them. They are off, and settlement as it is today pays on every day.

A day of a year without a file is neither open nor closed. The payout day of a payment is then unknown. The service starts and takes payments as always, and only the batches wait: each run of `pay-merchants-by-batch` ends as `HOLIDAYS_NOT_LISTED`, and `payout_batch_wait` keeps each merchant with that reason and the time it began to wait. A batch that was sent before is still read to its end. The first run of a release with the list pays all days that waited together.

## Add a year

1. Take the dates from the almanac of the year, see [Sources](#sources). Write every holiday, also one on a Saturday or a Sunday, and every substitute.
2. Check the dates against the law. It may have changed after the almanac was published, as it did for 2026.
3. Add the day of a national election of that year. The almanac may leave it out.
4. Copy the file of the year before, change the dates, and name the year in `holidays_of` of `banking_days.rs`.
5. Run `cargo test -p jaypay-business-zone` in `backend/`. It refuses a list that lacks a holiday with the same date each year, or the substitute of one on a weekend. It does not know the dates of the lunar calendar, and it does not know when two holidays fall on one weekday.

From October 1 the test `every_year_that_is_required_today_has_its_holidays_listed` fails until the next year is listed. The almanac of 2026 was published on June 30, 2025 and that of 2027 on June 29, 2026. October leaves three months after the publication for a later change of the law, and three months to release the list before a payment of December 31 needs it.

## A holiday that is announced later

The government can declare a holiday at any time, and the almanac does not have it. Add the date to the file of its year and release it before that day. Until then the service takes the day for a banking day.

## Sources

| What | Source |
| --- | --- |
| 2026 | [Calendar data of the Korea Astronomy and Space Science Institute](https://astro.kasi.re.kr/kor/life/post/calendarData?search_year=2026), which has the local elections of June 3 and Constitution Day but not Labor Day. May 1 is from the law |
| 2027 | [Calendar data of the same institute](https://astro.kasi.re.kr/kor/life/post/calendarData?search_year=2027), made on June 30, 2026, compared with the [announcement of the almanac](https://m.korea.kr/briefing/pressReleaseView.do?newsId=156768474) |
| Which days are holidays and which get a substitute | [Regulation on holidays of public offices](https://www.law.go.kr/LSW/lsInfoR.do?ancYnChk=0&efYd=20260511&lsiSeq=285779), articles 2 and 3. Labor Day and Constitution Day are in it [since 2026](https://www.mpm.go.kr/mpm/comm/newsPress/newsPressRelease/?cntId=4250&mode=view) |
| Closed days of the banks | The Bank of Korea is [closed](https://www.bok.or.kr/portal/main/contents.do?menuNo=200503) on public holidays, Labor Day and Saturdays. The Financial Services Commission [expected](https://fsc.go.kr/no010101/80030) most financial companies to close on a substitute holiday, and says that each decides by its own rules |

The institute says that its calendar data is not the official publication. The almanac in the gazette is, and its table was not read for these two lists.

Two days differ from what one may expect:

- Labor Day was a holiday of the banks and not of public offices until 2025. Since 2026 it is both, and it has a substitute, such as May 3, 2027.
- December 31 is a banking day. The stock exchange is closed, and the banks are [open](http://www.dhdaily.co.kr/news/articleView.html?idxno=25082), as reported for 2025. No notice of the banks for 2026 was found.
