/** The address of each logo. A few projects publish theirs only as a bitmap. */
export const LOGOS = import.meta.glob<string>("./icons/*.{svg,png}", { eager: true, query: "?url", import: "default" });
