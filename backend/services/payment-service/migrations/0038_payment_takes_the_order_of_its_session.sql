CREATE FUNCTION payment_takes_the_order_of_its_session() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.order_id := (SELECT checkout_session.order_id FROM checkout_session
                     WHERE checkout_session.session_id = NEW.request_id
                       AND checkout_session.merchant_id = NEW.franchise_id
                       AND checkout_session.amount = NEW.request_price);
    RETURN NEW;
END;
$$;

CREATE TRIGGER payment_takes_the_order_of_its_session BEFORE INSERT ON payment
    FOR EACH ROW EXECUTE FUNCTION payment_takes_the_order_of_its_session();
