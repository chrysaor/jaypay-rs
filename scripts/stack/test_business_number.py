import unittest

import business_number


class BusinessNumberTest(unittest.TestCase):
    def test_the_number_of_a_member_is_its_member_number_in_nine_digits_and_the_check_digit(self):
        self.assertEqual(business_number.of_member("1"), "0000000015")
        self.assertEqual(business_number.of_member(9001), "0000090012")
        self.assertEqual(business_number.of_member("123456"), "000123456" + str(business_number.check_digit("000123456")))

    def test_the_check_digit_weighs_the_nine_digits_and_carries_the_tens_of_the_ninth(self):
        self.assertEqual(business_number.check_digit("123456789"), 1)
        self.assertEqual(business_number.check_digit("000000001"), 5)
        self.assertEqual(business_number.check_digit("000000000"), 0)

    def test_every_number_starts_with_a_tax_office_nobody_has(self):
        for member in (1, 42, 999_999):
            self.assertTrue(business_number.of_member(member).startswith("000"))

    def test_a_member_number_that_would_reach_a_real_tax_office_gets_no_number(self):
        for member in (0, -1, 1_000_000, "abc"):
            with self.assertRaises(ValueError):
                business_number.of_member(member)


if __name__ == "__main__":
    unittest.main()
