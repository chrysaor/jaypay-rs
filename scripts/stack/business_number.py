WEIGHTS = (1, 3, 7, 1, 3, 7, 1, 3, 5)
MEMBERS = 1_000_000


def check_digit(first_nine):
    digits = [int(digit) for digit in first_nine]
    weighted = sum(digit * weight for digit, weight in zip(digits, WEIGHTS))
    return (10 - (weighted + digits[8] * 5 // 10) % 10) % 10


def of_member(membership_id):
    number = int(membership_id)
    if not 0 < number < MEMBERS:
        raise ValueError(f"member {membership_id} gets no business number, because only the numbers of the tax office 000, which does not exist, are free")
    first_nine = f"{number:09d}"
    return f"{first_nine}{check_digit(first_nine)}"
