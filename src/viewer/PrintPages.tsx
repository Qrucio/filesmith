import type { RefObject } from "react";
import type { PrintPage } from "./usePrintPdf";
import "../styles/pdf-tools.css";

interface Props {
  pageCss: string;
  pages: PrintPage[];
  containerRef: RefObject<HTMLDivElement | null>;
}

export function PrintPages({ pageCss, pages, containerRef }: Props) {
  return (
    <>
      {pageCss && <style media="print">{pageCss}</style>}
      <div className="reader-print" ref={containerRef} aria-hidden="true">
        {pages.map((item) => (
          <div
            className="reader-print-page"
            key={item.number}
            data-print-page={item.number}
            style={{
              page: item.pageName,
              width: `${item.widthPt}pt`,
              height: `${item.heightPt}pt`,
            }}
          >
            <img src={item.url} alt="" draggable={false} />
          </div>
        ))}
      </div>
    </>
  );
}
