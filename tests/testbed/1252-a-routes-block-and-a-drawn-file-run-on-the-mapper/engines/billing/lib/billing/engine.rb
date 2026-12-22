module Billing
  class Engine < Rails::Engine
    def draw_admin
      routes.draw do
        resources :invoices
      end
    end
  end
end
