"use client";

import Link from "next/link";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";

export function BcsLink() {
  const [member, setMember] = useState(false);
  useEffect(() => {
    fetch("/api/bcs/session", { cache: "no-store" })
      .then((response) => response.json())
      .then((session: { member?: boolean }) => setMember(session.member === true))
      .catch(() => setMember(false));
  }, []);
  if (!member) return null;
  return (
    <Link href="/bcs">
      <Button variant="outline" size="sm">
        BCS proposals
      </Button>
    </Link>
  );
}
