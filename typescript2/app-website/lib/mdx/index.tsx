import type { MDXComponents } from 'mdx/types';
import dynamic from 'next/dynamic';
import NextImage from 'next/image';
import { PostDrawing } from '@/app/(home)/blog/_lib/art';
import NewsletterForm from '@/components/newsletter-form';
import { AnimatedSvg } from './animated-svg';
import BamlBlock from './baml-block/baml-block-client';
import { BarChart } from './bar-chart';
import { CodeBlocks } from './code-blocks';
import { ComparisonTable } from './comparison-table';
import { DevSpotlight } from './dev-spotlight';
import { MDXMedia } from './media';
import { MDXNote } from './note';
import { ProblemStatement, TechniqueTitle, WhatIsSAP } from './sap/intro';
import { SkillResultsChart } from './skill-results-chart';
import { MDXTerm } from './term';
import { MDXTip } from './tip';
import Video from './video';

const BFCLDataComponent = dynamic(() => import('./bfcl/page'));

export const mdxComponents: MDXComponents = {
  AnimatedSvg: AnimatedSvg,
  BamlBlock: BamlBlock,
  BarChart: BarChart,
  BFCLDataComponent: BFCLDataComponent,
  CodeBlocks: CodeBlocks,
  ComparisonTable: ComparisonTable,
  Details: ({
    children,
    summary,
    ...props
  }: React.DetailedHTMLProps<
    React.DetailsHTMLAttributes<HTMLDetailsElement>,
    HTMLDetailsElement
  > & {
    summary: string;
  }) => (
    <details {...props}>
      {summary && <summary>{summary}</summary>}
      {children}
    </details>
  ),
  DevSpotlight: DevSpotlight,
  Image: NextImage,

  img: MDXMedia,
  NewsletterForm: NewsletterForm,
  Note: MDXNote,
  PostDrawing: PostDrawing,
  SapProblemStatement: ProblemStatement,
  SapTechniqueTitle: TechniqueTitle,
  SapWhatIsSAP: WhatIsSAP,
  SkillResultsChart: SkillResultsChart,
  Term: MDXTerm,
  Tip: MDXTip,
  Video: Video,
};
