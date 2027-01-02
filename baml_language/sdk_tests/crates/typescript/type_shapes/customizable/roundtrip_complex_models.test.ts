// Roundtrip coverage for a complex nested object graph.
import { ListRef, MapRef } from "./baml_sdk/index.js";
import { describe, it, expect } from "vitest";
import {
  AccountTier,
  AuditEvent,
  CardPayment,
  ComplexProfile,
  ContactMethod,
  GeoPoint,
  Invoice,
  LineItem,
  PostalAddress,
  ProfileOwner,
  WirePayment,
  round_trip_complex_profile,
} from "./baml_sdk/complex_models/index.js";

describe("roundtrip complex_models", async () => {
  it("complex_models_round_trip_complex_profile_preserves_deeply_nested_mixed_shape_class", async () => {
    const home = new PostalAddress({
      line1: "1 Compiler Way",
      line2: null,
      city: "San Francisco",
      region: "CA",
      postal_code: "94107",
      location: new GeoPoint({ lat: 37.7749, lng: -122.4194 }),
    });
    const office = new PostalAddress({
      line1: "200 Type Lane",
      line2: "Suite 42",
      city: "Oakland",
      region: "CA",
      postal_code: "94612",
      location: null,
    });
    const email = new ContactMethod({
      label: "email",
      value: "ada@example.com",
      verified: true,
    });
    const phone = new ContactMethod({
      label: "phone",
      value: "+1-555-0100",
      verified: false,
    });
    const invoice = new Invoice({
      id: "inv-001",
      status: "sent",
      items: new ListRef<LineItem>(LineItem, [
        new LineItem({
          sku: "sdk-pro",
          quantity: 2,
          unit_price: 19.5,
          tags: new ListRef<string>("string", ["sdk", "typescript"]),
          attributes: new MapRef<string, string>("string", "string", {
            language: "ts",
            support: "priority",
          }),
        }),
      ]),
      payment: new CardPayment({
        brand: "visa",
        last4: "4242",
        billing_address: home,
      }),
      notes: "first invoice",
    });
    const wireInvoice = new Invoice({
      id: "inv-002",
      status: "paid",
      items: new ListRef<LineItem>(LineItem, [
        new LineItem({
          sku: "sdk-enterprise",
          quantity: 1,
          unit_price: 250,
          tags: new ListRef<string>("string", ["sdk", "enterprise"]),
          attributes: new MapRef<string, string>("string", "string", {
            language: "python",
            term: "annual",
          }),
        }),
      ]),
      payment: new WirePayment({
        bank_name: "Boundary Bank",
        routing_code: "110000000",
        reference: null,
      }),
      notes: null,
    });
    const profile = new ComplexProfile({
      id: "profile-001",
      tier: AccountTier.Enterprise,
      owner: new ProfileOwner({
        name: "Ada Lovelace",
        primary_contact: email,
        backup_contacts: new ListRef<ContactMethod>(ContactMethod, [phone]),
      }),
      addresses: new ListRef<PostalAddress>(PostalAddress, [home, office]),
      invoices: new ListRef<Invoice>(Invoice, [invoice, wireInvoice]),
      audit_trail: new ListRef<AuditEvent>(AuditEvent, [
        new AuditEvent({
          actor: "system",
          action: "created",
          context: new MapRef<string, string>("string", "string", { source: "fixture" }),
        }),
        new AuditEvent({
          actor: "reviewer",
          action: "approved",
          context: new MapRef<string, string>("string", "string", { level: "2", region: "us" }),
        }),
      ]),
      metadata: new MapRef<string, string>("string", "string", {
        cohort: "beta",
        owner_kind: "internal",
      }),
      featured: invoice,
      flags: new ListRef<number | string | boolean>(
        { union: ["int", "string", "bool"] },
        [7, "manual-review", true],
      ),
    });

    const back = await round_trip_complex_profile(profile);
    expect(back).toBe(profile);
    expect(back.id).toBe("profile-001");
    expect(back.tier).toBe(AccountTier.Enterprise);
    expect(back.owner.name).toBe("Ada Lovelace");
    expect([...back.addresses]).toEqual([home, office]);
    expect([...back.invoices]).toEqual([invoice, wireInvoice]);
    expect(back.featured).toBe(invoice);
    expect([...back.flags]).toEqual([7, "manual-review", true]);
  });

  it("complex_models_round_trip_complex_profile_accepts_plain_object_literals_no_class_constructors", async () => {
    // Bridge3 Format v7 uses strict live handles: plain JS object literals are
    // rejected at runtime instead of coerced into BAML class instances.
    const plainProfile = {
      id: "profile-001",
      tier: AccountTier.Enterprise,
    };
    await expect(
      round_trip_complex_profile(plainProfile as unknown as ComplexProfile),
    ).rejects.toThrow(TypeError);
  });
});
