class ApplicationController < ActionController::Base
  def home
    login_path
    refunds_path
    store.refunds_path
    billing.refunds_path
    Billing::Engine.routes.url_helpers.invoices_path
    Rails.application.routes.url_helpers.invoices_path
  end
end
