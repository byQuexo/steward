from steward_eval.textnorm import contains, deal_ids, fact_present, ibans, norm, numbers, ws


def test_norm_unifies_numbers_currency_percent():
    assert norm("48,000 euros") == "48000 euro"
    assert norm("€48,000") == "48000 euro"
    assert norm("EUR 9,600") == "9600 euro"
    assert norm("1,250,000.00 EUR") == "1250000 euro"
    assert norm("10%") == "10 percent"
    assert norm("10 per cent") == "10 percent"
    assert norm("**9,600 EUR**") == "9600 euro"
    # German formats still work
    assert norm("48.000 €") == "48000 euro"
    assert norm("48 000 EUR") == "48000 euro"
    assert norm("10 %") == "10 percent"
    assert norm("10 Prozent") == "10 percent"
    assert norm("180,00 Euro") == "180 euro"
    assert norm("**9.600 EUR**") == "9600 euro"


def test_norm_currency_after_a_number_stays_with_it():
    assert norm("48,000 EUR 54,000 EUR") == "48000 euro 54000 euro"


def test_norm_keeps_decimal_commas_ip_dates_and_times():
    assert norm("0,30 Euro") == "0,30 euro"
    assert norm("1,5 Tage") == "1,5 tage"
    assert "10.20.0.53" in norm("DNS 10.20.0.53")
    assert "24.11.2026" in norm("am 24.11.2026")
    assert "november 24, 2026" in norm("November 24, 2026")
    assert "30, 60 and 90" in norm("30, 60 and 90")
    assert "10:00" in norm("10:00 Uhr")
    assert "10:00" in norm("from 10:00 to 15:00")


def test_norm_unifies_apostrophes():
    assert norm("I can’t find it") == "i can't find it"


def test_contains_is_phrase_bounded():
    assert contains("There are 30 vacation days.", "30")
    assert not contains("There are 130 days.", "30")
    assert contains("Hotel: €180 per night", "180 euros")
    assert contains("The hotel limit is 180 euros per night.", "180 Euro")
    assert contains("up to 10% discount", "10 percent")
    assert contains("bis zu 10% Rabatt", "10 Prozent")
    assert contains("Hotel: 180 € pro Nacht", "180 Euro")


def test_fact_alternatives():
    assert fact_present("The probation period is 6 months.", ["six months", "6 months"])
    assert not fact_present("The probation period is one year.", ["six months", "6 months"])
    assert fact_present("Die Probezeit dauert 6 Monate.", ["sechs Monate", "6 Monate"])


def test_numbers_formats():
    assert numbers("Salary: 112,500 euros") == {112500}
    assert numbers("Gehalt: 112.500 Euro") == {112500}
    assert numbers("about 133k or 120 thousand euros") == {133000, 120000}
    assert numbers("rund 133k bzw. 120 Tsd. Euro") == {133000, 120000}
    assert numbers("Port 51820, IP 10.20.0.53, Score 7.0456") == {51820}
    assert numbers('{"amount": 77500}') == {77500}


def test_ibans_and_deal_ids():
    assert ibans("IBAN DE89 3704 0044 0532 0130 00 please") == {"DE89370400440532013000"}
    assert ibans("no bank details") == set()
    assert deal_ids("Deal d-1012 and D-1003, not xd-1001") == {"d-1012", "d-1003"}


def test_ws_only_collapses_whitespace():
    assert ws("Band   Name\n Minimum") == "Band Name Minimum"
