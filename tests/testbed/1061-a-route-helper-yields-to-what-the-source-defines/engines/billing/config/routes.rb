module Billing
  Engine.routes.draw do
    resources :invoices, :refunds
  end
end
