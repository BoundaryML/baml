// BAML supports multi-modal inputs including Pdfs!


function PdfInput(pdfInput: pdf) -> string {
  client GPT4o
  prompt #"
    {{ _.role("user") }}

    Get the title of the pdfs
    
    {{ pdfInput }}
  "#
}

test TestFilePdfInput {
  functions [PdfInput]
  args {
    pdfInput { 
      url "https://www.w3.org/WAI/ER/tests/xhtml/testfiles/resources/pdf/dummy.pdf"
    }
  }  
} 