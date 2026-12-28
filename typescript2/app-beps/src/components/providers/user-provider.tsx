"use client";

import { createContext, useContext, useEffect, useState, ReactNode } from "react";
import { Id } from "../../../convex/_generated/dataModel";

interface User {
  _id: Id<"users">;
  name: string;
  // Includes both new roles and legacy roles (for backwards compatibility)
  role: "bdfl" | "team" | "unset" | "admin" | "shepherd" | "member";
  avatarUrl?: string;
  boundaryEmail?: string;
  slackUserId?: string;
  isSpecialAccount?: boolean;
  createdAt: number;
}

interface UserContextType {
  user: User | null;
  userId: Id<"users"> | null;
  isLoading: boolean;
  hasManagementPermissions: boolean;
  logout: () => void;
}

const UserContext = createContext<UserContextType | undefined>(undefined);

/**
 * Who is signed in, as the server reads it from the cookie the GitHub callback set. This only
 * decides what the UI shows; the server checks the cookie again on every write.
 */
export function UserProvider({ children }: { children: ReactNode }) {
  const [user, setUser] = useState<User | null>(null);
  const [isLoading, setIsLoading] = useState(true);

  useEffect(() => {
    // Where the user ID was kept before the server said who is signed in.
    localStorage.removeItem("bep-user-id");
    fetch("/api/beps/session")
      .then(async (response) => {
        const body = await response.json();
        if (!response.ok) throw new Error(body.error);
        setUser(body.user);
      })
      .catch((error) => console.error("Could not check who is signed in:", error))
      .finally(() => setIsLoading(false));
  }, []);

  // Check if user has management permissions (BDFL or Team, including legacy roles)
  const hasManagementPermissions = user ? (
    user.role === "bdfl" || user.role === "team" ||
    user.role === "admin" || user.role === "shepherd"
  ) : false;

  return (
    <UserContext.Provider
      value={{
        user,
        userId: user?._id ?? null,
        isLoading,
        hasManagementPermissions,
        logout: () => setUser(null),
      }}
    >
      {children}
    </UserContext.Provider>
  );
}

export function useUser() {
  const context = useContext(UserContext);
  if (context === undefined) {
    throw new Error("useUser must be used within a UserProvider");
  }
  return context;
}
