/** @type {import('next-sitemap').IConfig} */

const AGENT_PATHS = ['/agent', '/agent.md', '/llms.txt'];

module.exports = {
  additionalPaths: async (config) => {
    const now = new Date().toISOString();
    return AGENT_PATHS.map((loc) => ({
      changefreq: 'weekly',
      lastmod: now,
      loc,
      priority: 0.9,
    }));
  },
  generateRobotsTxt: true,
  robotsTxtOptions: {
    additionalSitemaps: [],
    transformRobotsTxt: async (_, robotsTxt) => {
      const withoutHost = robotsTxt.replace(
        `# Host\nHost: ${process.env.SITE_URL}\n\n`,
        '',
      );

      return withoutHost;
    },
  },
  siteUrl: process.env.SITE_URL || 'https://boundaryml.com',
};
