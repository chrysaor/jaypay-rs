# recharge-saga

The recharge saga of JayPay 0.9.0 (`MoneyRechargeSaga` in money-service) written with `durably-saga`, and the scenarios of its Java tests run against it. It is an example and a test of the crate, not part of it: every JayPay type lives here.

## How it differs from the Java saga

- The request and the start of the saga commit in one transaction: `request_recharge` stores the wallet change and calls `deliver`. Java published `RechargingRequestCreatedEvent` and a tracking processor started the saga later.
- Every reply carries the recharge id, so there are no association values such as `checkMembershipId`.
- A command that cannot be sent is retried by the outbox until it is sent. Java logged the failure and waited for the deadline. The commands of one recharge are sent in the order of its steps, so a rollback is never sent before the charge it rolls back.
- Deadlines are rows that commit with each step, so they are not lost and the sweep (`RechargeSweeper`, `RechargeSweptEvent`) is gone.
- A deadline that passes before the charge was sent fails the recharge without a rollback. Java also sent a rollback then.

## The Java tests and their scenarios here

| Java test | Test in `tests/recharge.rs` |
| --- | --- |
| `RechargeSagaAnswersTest.aRechargeTheBankConfirmsCreditsTheWalletOnce` | `a_recharge_the_bank_confirms_credits_the_wallet_once` |
| `RechargeSagaAnswersTest.aRechargeTheBankConfirmsTellsOtherServicesOnceThatTheWalletWasIncreased` | `a_recharge_the_bank_confirms_tells_other_services_once_that_the_wallet_was_increased` |
| `RechargeSagaAnswersTest.aRechargeTheBankConfirmsReportsItsRequestAndItsWalletIncreaseToTheFlowTopic` | `a_recharge_the_bank_confirms_tells_other_services_once_that_the_wallet_was_increased`, for the `wallet-recharged` command. The flow topic is not part of the saga. |
| `RechargeSagaAnswersTest.aRechargeTheBankRefusesFailsAndLeavesTheBalance` | `a_recharge_the_bank_refuses_fails_and_leaves_the_balance` |
| `RechargeSagaAnswersTest.aRechargeTheBankRefusesReportsWhyItFailed` | `a_recharge_the_bank_refuses_reports_why_it_failed` |
| `RechargeSagaAnswersTest.aRechargeOfAMemberMembershipDoesNotConfirmReportsWhyItFailed` | `a_recharge_of_a_member_membership_does_not_confirm_reports_why_it_failed` |
| `RechargeSagaAnswersTest.aRechargeOfAMemberWithoutAWalletOpensAWalletWithItsAggregate` | `a_recharge_of_a_member_without_a_wallet_opens_a_wallet` |
| `RechargeSagaAnswersTest.aRepeatOfACreditedRechargeAfterTheMemberAndTheAccountChangeAnswersTheFirstResultWithoutChargingAgain` | `a_repeat_of_a_credited_recharge_after_the_member_and_the_account_change_answers_the_first_result_without_charging_again` |
| `RechargeSagaAnswersTest.aRechargeWhoseAccountLookupAnswerIsLostStoresNothingAndTheRepeatCreditsOnce` | `a_recharge_whose_request_rolls_back_stores_nothing_and_the_repeat_credits_once`, for the saga's part: a request that does not commit leaves nothing. |
| `RechargeSagaAnswersTest.aRechargeWhoseAccountLookupFailsWith5xxStoresNothingAndTheRepeatCreditsOnce` | `a_recharge_whose_request_rolls_back_stores_nothing_and_the_repeat_credits_once`, as above. |
| `RechargeSagaTest.readsAnEventAndACommandWithAFieldThisReleaseDoesNotKnow` | `reads_a_message_and_a_command_with_a_field_this_release_does_not_know` |
| `RechargeSagaTest.aRechargeWhoseChargeTheBankConfirmsAfterTheDeadlineIsRolledBackWithoutTellingThatTheWalletWasIncreased` | `a_recharge_whose_charge_the_bank_confirms_after_the_deadline_is_rolled_back_without_telling_that_the_wallet_was_increased` |
| `RechargeSagaTest.aRechargeOfAMemberThatMembershipDoesNotConfirmFailsBeforeTheBank` | `a_recharge_of_a_member_that_membership_does_not_confirm_fails_before_the_bank` |
| `RechargeSagaTest.aRechargeMembershipNeverAnswersFailsAtTheDeadlineBeforeTheBank` | `a_recharge_membership_never_answers_fails_at_the_deadline_before_the_bank` |
| `RechargeSagaTest.aRechargeWhoseMembershipCheckCannotBeDeliveredFailsAtTheDeadlineBeforeTheBank` | `a_recharge_whose_membership_check_cannot_be_delivered_fails_at_the_deadline_before_the_bank` |
| `RechargeSagaTest.aRechargeFromAnAccountThatFailsTheCheckStopsBeforeTheBankAndFails` | `a_recharge_from_an_account_that_fails_the_check_stops_before_the_bank_and_fails` |
| `RechargeSagaTest.aRechargeTheBankNeverConfirmsFailsAtTheDeadlineAndIsRolledBack` | `a_recharge_the_bank_never_confirms_fails_at_the_deadline_and_is_rolled_back` |
| `RechargeSagaTest.aRechargeThatMissesItsDeadlineReportsTheDeadline` | `a_recharge_that_misses_its_deadline_reports_the_deadline` |
| `RechargeSagaTest.aRepeatOfARechargeTheMemberCheckRefusedStaysFailedAfterTheMemberIsConfirmedAgain` | `a_repeat_of_a_recharge_the_member_check_refused_stays_failed_after_the_member_is_confirmed_again` |
| `RechargeSagaTest.aRechargeWhoseAccountCheckIsNeverAnsweredFailsAtTheDeadlineWithoutACharge` | `a_recharge_whose_account_check_is_never_answered_fails_at_the_deadline_without_a_charge` |
| `RechargeSagaTest.aRechargeWhoseAccountCheckCannotBeDeliveredFailsAtTheDeadlineWithoutACharge` | `a_recharge_whose_account_check_cannot_be_delivered_fails_at_the_deadline_without_a_charge` |
| `RechargeSagaTest.aRepeatOfARechargeTheAccountCheckRefusedStaysFailedAfterTheAccountPasses` | `a_repeat_of_a_recharge_the_account_check_refused_stays_failed_after_the_account_passes` |
| `RechargeSagaTest.aRechargeWhoseChargeCannotBeDeliveredFailsAtTheDeadlineWithoutCreditingTheWallet` | `a_recharge_whose_charge_cannot_be_delivered_fails_at_the_deadline_and_its_rollback_waits_for_the_charge` |
| `RechargeSagaTest.aRepeatWhileTheChargeIsUnansweredChargesNothingAgainAndTheDeadlineRollsTheChargeBackOnce` | `a_repeat_while_the_charge_is_unanswered_charges_nothing_again_and_the_deadline_rolls_the_charge_back_once` |
| `RechargeSagaTest.aRechargeWhoseRollbackAnswerIsLostIsRolledBackAgainAndIsNotChargedAgain` | `a_recharge_whose_rollback_answer_is_lost_is_rolled_back_again_and_is_not_charged_again` |
| `RechargeSagaTest.aRollbackBankingServiceRefusesIsSentAgainUntilBankingServiceTakesIt` | `a_rollback_banking_service_refuses_is_sent_again_until_banking_service_takes_it`. The outbox sends it again, not the rollback deadline. |
| `RechargeSagaTest.aRollbackThatIsNeverConfirmedStopsAfterItsAttemptsAndLeavesTheRechargeRollbackUnconfirmed` | `a_rollback_that_is_never_taken_stops_after_its_attempts_and_leaves_the_recharge_rollback_unconfirmed` |
| `RechargeSagaTest.aRollbackWhoseRefundTheBankHasNotConfirmedIsSentAgainUntilTheRefundIsConfirmed` | `a_rollback_whose_refund_the_bank_has_not_confirmed_is_sent_again_until_the_refund_is_confirmed` |
| `RechargeSagaTest.aRollbackWhoseRefundIsNeverConfirmedStopsAfterItsAttemptsAndLeavesTheRechargeRollbackUnconfirmed` | `a_rollback_whose_refund_is_never_confirmed_stops_after_its_attempts_and_leaves_the_recharge_rollback_unconfirmed` |
| `RechargeSagaTest.aRollbackWhoseRefundTheBankRefusesLeavesTheRechargeRollbackUnconfirmedWithoutSendingItAgain` | `a_rollback_whose_refund_the_bank_refuses_leaves_the_recharge_rollback_unconfirmed_without_sending_it_again` |
| `RechargeSagaTest.aRechargeWaitingForTheBankWhoseDeadlineIsLostStillFailsAndIsRolledBackOnce` | `a_recharge_waiting_for_the_bank_while_every_process_restarts_still_fails_and_is_rolled_back_once` |
| `RechargeSagaTest.aRechargeWhoseDeadlineIsLostIsRolledBackOnceWhileSeveralInstancesSweepAtOnce` | `a_recharge_whose_deadline_several_processes_run_at_once_is_rolled_back_once` |
| `RechargeSagaTest.aRollbackWhoseRetryIsLostIsStillSentUpToItsAttemptsAndLeavesTheRechargeRollbackUnconfirmed` | `a_rollback_whose_processes_restart_between_its_retries_is_still_sent_up_to_its_attempts` |
| `RechargeSagaFirstStartTest.aRechargeRequestedBeforeTheSagaProcessorFirstStartsIsStillProcessed` | `a_recharge_requested_before_any_process_sends_its_commands_is_still_processed` |
| (none) | `a_reply_delivered_twice_moves_the_recharge_once` |

Not here, because they test the HTTP adapter or the wallet, not the saga:

- `RechargeSagaTest.aRechargeOfAMemberWithoutARegisteredAccountFailsAtOnce` and `aRechargeOfAMemberWithoutARegisteredAccountReportsThatItsRequestFailed`: the account lookup over HTTP happens before the saga starts.
- `RechargeSagaTest.openingAWalletTwiceKeepsItsFirstAggregate`: the wallet endpoint.
