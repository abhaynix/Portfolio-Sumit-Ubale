import { Link } from 'react-router-dom'

/** Closing "enquire" panel shared by the gallery and service pages. */
export function EnquireCta() {
  return (
    <section className="section service-cta">
      <div className="container">
        <div className="cta-box">
          <h2 className="heading-lg">Ready to capture your story?</h2>
          <p className="body-lg">Let's create something timeless together.</p>
          <Link to="/#contact" className="btn btn--solid">Enquire Now</Link>
        </div>
      </div>
    </section>
  )
}
