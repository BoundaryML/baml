/* eslint-disable @next/next/no-img-element */

import { LOGO_ASPECT } from './og-assets';

export const OG_SIZE = { height: 630, width: 1200 };
const LOGO_HEIGHT = 44;
export const OG_CONTENT_TYPE = 'image/png';

const BLACK = '#0F0F0F';
const HEAD = '#FEFEFE';
const BODY = '#ABABA6';
const MUTED = '#828280';

export interface OgCardProps {
  title: string;
  description?: string;
  footer: string;
  logo: string;
  painting: string;
  titleFontSize: number;
  avatars?: { src: string; handle: string }[];
  photo?: string;
}

export function OgCard({
  title,
  description,
  footer,
  logo,
  painting,
  titleFontSize,
  avatars,
  photo,
}: OgCardProps) {
  const imageWidth = photo ? 620 : 400;

  return (
    <div
      style={{
        backgroundColor: BLACK,
        display: 'flex',
        fontFamily: 'Geist',
        height: '100%',
        width: '100%',
      }}
    >
      <div
        style={{
          display: 'flex',
          flex: 1,
          flexDirection: 'column',
          padding: '60px 64px',
        }}
      >
        <img
          alt="Boundary"
          height={LOGO_HEIGHT}
          src={logo}
          width={Math.round(LOGO_HEIGHT * LOGO_ASPECT)}
        />
        <div
          style={{
            display: 'flex',
            flex: 1,
            flexDirection: 'column',
            justifyContent: 'center',
          }}
        >
          <div
            style={{
              color: HEAD,
              display: 'flex',
              fontFamily: 'Lexend',
              fontSize: titleFontSize,
              fontWeight: 500,
              letterSpacing: -1,
              lineHeight: 1.12,
            }}
          >
            {title}
          </div>
          {description ? (
            <div
              style={{
                color: BODY,
                display: 'flex',
                fontSize: 26,
                lineHeight: 1.4,
                marginTop: 24,
              }}
            >
              {description}
            </div>
          ) : null}
          {avatars?.length ? (
            <div style={{ display: 'flex', gap: 36, marginTop: 36 }}>
              {avatars.map((a) => (
                <div
                  key={a.handle}
                  style={{ alignItems: 'center', display: 'flex', gap: 16 }}
                >
                  <img
                    alt={a.handle}
                    height={72}
                    src={a.src}
                    style={{ borderRadius: 999 }}
                    width={72}
                  />
                  <div style={{ color: BODY, fontSize: 22 }}>{a.handle}</div>
                </div>
              ))}
            </div>
          ) : null}
        </div>
        <div style={{ color: MUTED, display: 'flex', fontSize: 22 }}>
          {footer}
        </div>
      </div>
      <img
        alt=""
        height={630}
        src={photo ?? painting}
        style={{ height: 630, objectFit: 'cover', width: imageWidth }}
        width={imageWidth}
      />
    </div>
  );
}
