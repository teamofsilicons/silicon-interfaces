import unittest

import dns


class InterfaceDnsTest(unittest.TestCase):
    def setUp(self):
        self.zone = {
            "domain": dns.DOMAIN,
            "email_type": "MX",
            "records": [
                {"Name": "mail", "Type": "A", "Address": "8.8.8.8", "TTL": "300", "MXPref": "10"},
                {"Name": "@", "Type": "MX", "Address": "mail.example.com", "TTL": "300", "MXPref": "10"},
            ],
        }

    def test_adds_only_two_records_and_preserves_other_records(self):
        candidate, added = dns.plan(self.zone, "8.8.4.4")
        self.assertEqual({r["Name"] for r in added}, {"interfaces", "api.interfaces"})
        self.assertTrue(all(r["Type"] == "A" and r["Address"] == "8.8.4.4" for r in added))
        dns.verify(self.zone, candidate, "8.8.4.4")
        self.assertEqual(dns.plan(candidate, "8.8.4.4")[1], [])

    def test_conflicting_existing_record_is_rejected(self):
        zone = dict(self.zone, records=self.zone["records"] + [
            {"Name": "interfaces", "Type": "A", "Address": "8.8.8.8", "TTL": "300", "MXPref": "10"}
        ])
        with self.assertRaises(dns.DNSFailure):
            dns.plan(zone, "8.8.4.4")

    def test_rejects_lost_unrelated_records_and_mail_setting(self):
        candidate, _ = dns.plan(self.zone, "8.8.4.4")
        with self.assertRaises(dns.DNSFailure):
            dns.verify(self.zone, dict(candidate, records=candidate["records"][1:]), "8.8.4.4")
        with self.assertRaises(dns.DNSFailure):
            dns.verify(self.zone, dict(candidate, email_type="FWD"), "8.8.4.4")


if __name__ == "__main__":
    unittest.main()
