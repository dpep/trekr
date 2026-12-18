module Billing
  class InvoicesController < ActionController::Base
    def index
      Rails.application.routes.url_helpers.invoices_path
      Engine.routes.url_helpers.invoices_path
    end
  end
end
