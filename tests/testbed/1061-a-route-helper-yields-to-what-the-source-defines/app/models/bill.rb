class Bill
  include Billing::Engine.routes.url_helpers

  def link
    invoices_path
    login_path
  end
end
