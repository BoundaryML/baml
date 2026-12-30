'use client';
export default function Video({
  src,
  title,
  width,
  height,
}: {
  src: string;
  title: string;
  width: number;
  height: number;
}) {
  return (
    <div className="flex w-full justify-center">
      {/* {title} */}
      <video
        autoPlay
        className=""
        height={height ?? 'auto'}
        loop
        muted
        playsInline
        width={width ?? '100%'}
      >
        <source src={src} type="video/mp4" />
        <p>Error rendering video</p>
      </video>
    </div>
  );
}
